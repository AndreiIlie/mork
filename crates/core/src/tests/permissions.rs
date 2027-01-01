use super::*;
use crate::decide::Intent;
use mork_types::action::ActionWhat;
use mork_types::ask::Ask;
use mork_types::config::{Cli, PoolConfig};
use mork_types::door_call::{DoorCall, Phase, Verdict};
use mork_types::lookback::{Read, Run};
use mork_types::memory::{GENERAL, MemoryFile};
use mork_types::note::{Note, NoteWhat};
use mork_types::orchestrator::ReviewSection;
use mork_types::plan::{ApprovedPlan, Deliverable, Plan};
use mork_types::reply::Intent as MessageIntent;
use mork_types::review::{
    PendingTriage, Raised, Review, Round, Thread, ThreadReply, TriageItem, Verdict as ReviewVerdict,
};
use mork_types::state::{AgentStatus, Retiring, Sender};
use mork_types::{AgentKey, AskId, CardId, ProjectId, Sha};

const OTHER_CARD: &str = "app-2";
const REV: &str = "branch-app-app-1";
const OTHER_REV: &str = "branch-app-app-2";
const PR_REV: &str = "pr-app-7";
const DREAM: &str = "lookback-app-1";

fn op() -> Sender {
    Sender::Operator
}
fn app_orch() -> Sender {
    Sender::Orchestrator("app".into())
}
fn other_orch() -> Sender {
    Sender::Orchestrator("other".into())
}
fn agent(key: &str) -> Sender {
    Sender::Agent(key.into())
}

fn put_ask(e: &mut Engine, id: &str, place: &str, card: Option<&str>, kind: AskKind, color: Color, by: Option<&str>) {
    let mut ask = Ask::new(id.into(), place, card.map(CardId::new), kind, color, "question");
    ask.agent = by.map(AgentKey::new);
    e.state.commit(&[Change::PutAsk(ask)]);
}

fn door_engine(plan: &str, nonce: &str) -> (Engine, ActionId, AskId, Verdict) {
    let mut e = Engine::local().with_project("other");
    put_card(&mut e, CARD, "app", Mode::Full, Stage::Build);
    put_agent(&mut e, "app-1/builder", Role::Builder, CARD, None);
    let (id, ask, verdict) = raise_door(&mut e, plan, "{}", nonce);
    (e, id, ask, verdict)
}

fn raise_door(e: &mut Engine, plan: &str, params: &str, nonce: &str) -> (ActionId, AskId, Verdict) {
    let call = Box::new(DoorCall {
        from: agent("app-1/builder"),
        place: CARD.into(),
        card: Some(CARD.into()),
        job: None,
        turn: None,
        target: "db".into(),
        op: "misc.run".into(),
        params: params.into(),
        plan: plan.into(),
        nonce: nonce.into(),
    });
    let verdict = Verdict::new("outside", "needs operator approval");
    let d = e.send(Event::DoorAsked { call, validator: verdict.clone(), stopped: vec![], door: None });
    let ask: AskId = d.answer.unwrap().unwrap()["door"]["ask"].as_str().unwrap().into();
    let id = e.state.asks[ask.as_str()].action.clone().unwrap();
    (id, ask, verdict)
}

fn brief_engine(visual: bool, outline_approved: bool) -> (Engine, AskId) {
    let mut e = Engine::local().with_project("other").with_scores();
    let mut c = put_card(&mut e, CARD, "app", Mode::Full, Stage::Brief);
    c.visual = visual;
    c.recap = true;
    c.draft = Some("Plan text".into());
    let difficulty = mork_types::choice::Difficulty::for_seat("builder", "backend=2.0").unwrap();
    c.plan = Some(Plan {
        deliverables: vec![Deliverable {
            name: "One".into(),
            intent: "Do it".into(),
            difficulty: Some(difficulty),
            ..Default::default()
        }],
        current: 0,
        handoff: Some("Handoff".into()),
    });
    if outline_approved {
        c.approval = Some(Approval { by: op(), via: ApprovedVia::Approve, at_ms: e.now });
    }
    e.state.commit(&[Change::PutCard(Box::new(c))]);
    put_agent(&mut e, "app-1/builder", Role::Builder, CARD, None);
    put_agent(&mut e, "app-1/researcher-1", Role::Researcher, "app-1/researcher-1/dm", Some("app-1/builder"));
    let ask = AskId::new(format!("{CARD}/approve-brief/1"));
    put_ask(&mut e, ask.as_str(), CARD, Some(CARD), AskKind::ApproveBrief, Color::Yellow, Some("app-1/builder"));
    (e, ask)
}

fn put_held_action(e: &mut Engine, id: &str, what: ActionWhat) -> ActionId {
    let key = what.key();
    let a = Action {
        id: id.into(),
        what,
        key,
        status: ActionStatus::Held,
        result: None,
        words: Some("held".into()),
        attempts: 1,
        created_ms: e.now,
        done_ms: None,
        cancelled: false,
        door: None,
        unwritten: None,
        withdrawn: false,
    };
    e.state.commit(&[Change::PutAction(Box::new(a))]);
    id.into()
}

fn put_memory(e: &mut Engine, memory: &str, name: &str) {
    let f = MemoryFile {
        memory: memory.into(),
        name: name.into(),
        description: "desc".into(),
        text: "body".into(),
        writer: "operator".into(),
        origin: "operator".into(),
        written_ms: e.now,
        reads: 0,
        last_read_ms: None,
    };
    e.state.commit(&[Change::PutMemoryFile(Box::new(f))]);
}

fn put_note(e: &mut Engine, id: u64, project: &str, what: NoteWhat) {
    let note = Note { id, project: Some(project.into()), card: None, seat: None, time: e.now, what };
    e.state.commit(&[Change::PutNote(Box::new(note))]);
}

fn set_mork_project(e: &mut Engine, project: Option<&str>) {
    e.config.mork.project = project.map(ProjectId::new);
}

fn round(n: u32, commit: &str, verdict: Option<ReviewVerdict>, asked: Option<u64>, named: Vec<u32>) -> Round {
    Round {
        size: None,
        n,
        head: Some(HEAD.into()),
        commit: commit.into(),
        base: BASE.into(),
        image: None,
        test_changes: Default::default(),
        files: Default::default(),
        carried: Default::default(),
        asked,
        verdict,
        submitted: None,
        named,
        reviewers: Default::default(),
    }
}

fn raised(n: u32, round: u32, by: &str, comment: Option<u64>) -> Raised {
    let thread = comment.map(|_| Thread {
        replies: vec![ThreadReply { id: 99, by: "colleague".into(), at: "t".into(), text: "why?".into() }],
        resolved: None,
    });
    Raised {
        n,
        round,
        by: by.into(),
        file: "lib.rs".into(),
        line: i64::from(n),
        summary: ISSUE.into(),
        proof: "proof".into(),
        action: None,
        comment,
        resolved: false,
        declined: false,
        withdrawn: false,
        thread,
        thread_error: None,
        answer: None,
        dropped: None,
        dropped_words: None,
    }
}

fn set_idle(e: &mut Engine, owner: &str) {
    let mut a = e.state.agents[owner].clone();
    a.status = AgentStatus::Idle;
    e.state.commit(&[Change::PutAgent(a)]);
}

fn attach_working_job(e: &mut Engine, owner: &str, head: &str, seen: u64) {
    // Advance clock so each attached turn gets its own job ID instead of overwriting the previous one.
    e.now += 1;
    let mut job = e.job(owner, JobKind::Turn, None);
    assert!(!e.state.jobs.contains_key(&job.id), "duplicate job id {}", job.id);
    job.head = Some(Sha::new(head));
    job.seen = Some(seen);
    let jid = job.id.clone();
    let mut a = e.state.agents[owner].clone();
    a.status = AgentStatus::Working { job: jid };
    e.state.commit(&[Change::PutJob(job), Change::PutAgent(a)]);
}

fn raise_work_question(e: &mut Engine, owner: &str) -> AskId {
    e.container(CARD, "builder", Some(BASE));
    let mut a = e.state.agents[owner].clone();
    a.owed = Some(Owed::Wake);
    e.state.commit(&[Change::PutAgent(a)]);
    e.now += 1;
    let job = e.job(owner, JobKind::Turn, None);
    let id = job.id.clone();
    e.send(Event::TurnPrepared { job, session: None });
    e.send(Event::JobRunning { id: id.clone() });
    let reply = json!({
        "schema": SCHEMA_VERSION, "outcome": "working", "messages": [], "findings": [], "risks": [],
        "hand": {"color": "yellow", "headline": "question", "message": "which option?", "ask": true},
        "review": null,
    });
    e.finish(id, reply, vec![]);
    only(e.state.asks.values().filter(|a| a.open && a.kind == AskKind::Answer)).id.clone()
}

fn finding_engine(rev: &str, of: Option<&str>, pr: Option<u64>) -> Engine {
    let mut e = Engine::local().with_project("other");
    if let Some(card) = of {
        put_card(&mut e, card, "app", Mode::Full, Stage::Build);
        put_agent(&mut e, &format!("{card}/builder"), Role::Builder, card, None);
    }
    let mut rc = put_card(&mut e, rev, "app", Mode::Review, Stage::Review);
    rc.pr = pr;
    rc.head = Some(HEAD.into());
    rc.review = Some(Box::new(Review {
        of: of.map(CardId::new),
        rounds: vec![
            round(1, "c1", Some(ReviewVerdict::Failed), Some(1), vec![1]),
            round(2, "c2", None, Some(10), vec![]),
        ],
        raised: vec![raised(1, 1, "reviewer-1", pr.map(|_| 11)), raised(2, 2, "reviewer-1", pr.map(|_| 12))],
        ..Review::default()
    }));
    e.state.commit(&[Change::PutCard(Box::new(rc))]);
    let foreman = format!("{rev}/foreman");
    let r1 = format!("{rev}/reviewer-1");
    let r2 = format!("{rev}/reviewer-2");
    put_agent(&mut e, &foreman, Role::Foreman, rev, None);
    put_agent(&mut e, &r1, Role::Reviewer, &format!("{rev}/reviewer-1/dm"), Some(&foreman));
    put_agent(&mut e, &r2, Role::Reviewer, &format!("{rev}/reviewer-2/dm"), Some(&foreman));
    attach_working_job(&mut e, &foreman, "c2", 11);
    attach_working_job(&mut e, &r1, "c2", 11);
    attach_working_job(&mut e, &r2, "c2", 11);
    for key in [&foreman, &r1, &r2] {
        let AgentStatus::Working { job } = &e.state.agents[key.as_str()].status else {
            panic!("{key} should be working");
        };
        assert_eq!(e.state.jobs[job].owner.as_str(), key);
    }
    e
}

fn triage_engine(flagged: bool, open: bool) -> Engine {
    let mut e = finding_engine(REV, Some(CARD), None);
    let ask_id = format!("{CARD}/triage/1");
    put_ask(&mut e, &ask_id, CARD, Some(CARD), AskKind::Triage, Color::Red, None);
    if !open {
        let mut ask = e.state.asks[ask_id.as_str()].clone();
        ask.close();
        e.state.commit(&[Change::PutAsk(ask)]);
    }
    let mut c = e.state.cards[CARD].clone();
    c.triage = Some(PendingTriage {
        ask: ask_id.into(),
        review: REV.into(),
        round: 1,
        commit: "c1".into(),
        head: Some(HEAD.into()),
        items: vec![TriageItem { pos: 1, n: 1 }],
        suite_failure: None,
        from_verification: false,
        tip: None,
        stalemate: flagged,
        not_converging: false,
    });
    e.state.commit(&[Change::PutCard(Box::new(c))]);
    e
}

fn approved_full_card(e: &mut Engine, preview: bool) {
    let mut c = put_card(e, CARD, "app", Mode::Full, Stage::Build);
    let approval = Approval { by: op(), via: ApprovedVia::Approve, at_ms: e.now };
    c.approval = Some(approval.clone());
    c.plan = Some(Plan {
        deliverables: vec![Deliverable {
            name: "One".into(),
            approved: Some(ApprovedPlan { text: "plan".into(), approval, risks: vec![], verified: None }),
            ..Default::default()
        }],
        current: 0,
        handoff: None,
    });
    c.port = Some(21000);
    c.preview = preview;
    e.state.commit(&[Change::PutCard(Box::new(c))]);
    put_agent(e, "app-1/builder", Role::Builder, CARD, None);
    put_agent(e, "app-1/researcher-1", Role::Researcher, "app-1/researcher-1/dm", Some("app-1/builder"));
    e.container(CARD, "builder", Some(BASE));
}

#[test]
fn only_the_operator_answers_a_door_ask_and_an_approval_covers_that_call_once() {
    let (mut e, action_id, ask_id, verdict) = door_engine("plan-a", "n1");
    let (second_action, second_ask, _) = raise_door(&mut e, "plan-b", "{\"b\":1}", "n2");
    for from in [app_orch(), other_orch(), agent("app-1/builder"), Sender::Pa] {
        for cmd in [
            Command::DoorOnce { ask: ask_id.clone() },
            Command::DoorNo { ask: ask_id.clone() },
            Command::ActionDrop { action: action_id.clone() },
            Command::ActionDone { action: action_id.clone(), note: "done".into() },
            Command::ActionRetry { action: action_id.clone() },
        ] {
            e.assert_buzzed(from.clone(), cmd);
        }
    }

    // Operator cannot retry a door call or mark an unrun call done, but can drop it.
    e.assert_refused(op(), Command::ActionRetry { action: action_id.clone() });
    e.assert_refused(op(), Command::ActionDone { action: action_id.clone(), note: "done".into() });
    let mut dropped_copy = clone_engine(&e);
    dropped_copy.assert_ok(op(), Command::ActionDrop { action: action_id.clone() });
    assert_eq!(dropped_copy.state.actions[action_id.as_str()].status, ActionStatus::Dropped);
    assert_eq!(dropped_copy.state.actions[action_id.as_str()].door.as_ref().unwrap().phase, Phase::Refused);
    assert!(!dropped_copy.state.asks[ask_id.as_str()].open);
    assert_eq!(dropped_copy.state.actions[second_action.as_str()].status, ActionStatus::Held);
    assert!(dropped_copy.state.asks[second_ask.as_str()].open);

    let mut refused_copy = clone_engine(&e);
    refused_copy.assert_ok(op(), Command::DoorNo { ask: second_ask.clone() });
    assert_eq!(refused_copy.state.actions[second_action.as_str()].status, ActionStatus::Dropped);
    assert_eq!(refused_copy.state.actions[second_action.as_str()].door.as_ref().unwrap().phase, Phase::Refused);
    assert!(!refused_copy.state.asks[second_ask.as_str()].open);
    assert_eq!(refused_copy.state.actions[action_id.as_str()].status, ActionStatus::Held);
    assert!(refused_copy.state.asks[ask_id.as_str()].open);

    let d = e.send(Event::Command { from: op(), cmd: Command::DoorOnce { ask: ask_id.clone() } });
    assert!(d.answer.unwrap().is_ok());
    assert_eq!(d.intents.iter().filter(|i| matches!(i, Intent::RunAction { .. })).count(), 1);
    assert!(d.intents.contains(&Intent::RunAction { id: action_id.clone() }));
    assert!(!e.state.asks[ask_id.as_str()].open);
    assert_eq!(e.state.actions[action_id.as_str()].door.as_ref().unwrap().phase, Phase::Approved);
    assert_eq!(e.state.actions[action_id.as_str()].door.as_ref().unwrap().approval.as_ref().unwrap().consumed_ms, None);
    assert_eq!(e.state.actions[second_action.as_str()].status, ActionStatus::Held);
    assert_eq!(e.state.actions[second_action.as_str()].door.as_ref().unwrap().phase, Phase::Asked);
    assert!(e.state.actions[second_action.as_str()].door.as_ref().unwrap().approval.is_none());
    assert!(e.state.asks[second_ask.as_str()].open);
    e.assert_refused(op(), Command::DoorOnce { ask: ask_id });

    let wrong_verdict = Verdict::new("outside", "changed allowlist");
    for prepared in
        [json!({"plan": "plan-other", "verdict": verdict}), json!({"plan": "plan-a", "verdict": wrong_verdict})]
    {
        let mut copy = clone_engine(&e);
        let d = copy.send(Event::ActionStarted { id: action_id.clone(), prepared: Some(prepared) });
        assert!(!d.journal.iter().any(|j| j.kind == "action.started"));
        assert_eq!(copy.state.actions[action_id.as_str()].status, ActionStatus::Dropped);
        assert_eq!(
            copy.state.actions[action_id.as_str()].door.as_ref().unwrap().approval.as_ref().unwrap().consumed_ms,
            None
        );
    }

    let ok_prepared = json!({"plan": "plan-a", "verdict": verdict});
    let d = e.send(Event::ActionStarted { id: action_id.clone(), prepared: Some(ok_prepared.clone()) });
    assert!(d.journal.iter().any(|j| j.kind == "action.started"));
    assert_eq!(e.state.actions[action_id.as_str()].status, ActionStatus::Started);
    let consumed = e.state.actions[action_id.as_str()].door.as_ref().unwrap().approval.as_ref().unwrap().consumed_ms;
    assert!(consumed.is_some());

    // Simulating a second dispatch with the already-consumed approval must drop it.
    let mut replay = clone_engine(&e);
    let mut a = replay.state.actions[action_id.as_str()].clone();
    a.status = ActionStatus::Pending;
    replay.state.commit(&[Change::PutAction(Box::new(a))]);
    let d = replay.send(Event::ActionStarted { id: action_id.clone(), prepared: Some(ok_prepared) });
    assert!(!d.journal.iter().any(|j| j.kind == "action.started"));
    assert_eq!(replay.state.actions[action_id.as_str()].status, ActionStatus::Dropped);
}

#[test]
fn only_the_operator_settles_a_held_action() {
    let mut e = Engine::local().with_project("other");
    put_card(&mut e, CARD, "app", Mode::Full, Stage::Merging);
    let move_id = put_held_action(
        &mut e,
        "act-move",
        ActionWhat::MoveBase {
            card: CARD.into(),
            project: "app".into(),
            base: "main".into(),
            from: BASE.into(),
            target: HEAD.into(),
        },
    );
    let at = e.now;
    let fetch_id = put_held_action(&mut e, "act-fetch", ActionWhat::Fetch { project: "app".into(), at });
    for id in [&move_id, &fetch_id] {
        for from in [app_orch(), other_orch(), agent("app-1/builder")] {
            for cmd in [
                Command::ActionRetry { action: id.clone() },
                Command::ActionDrop { action: id.clone() },
                Command::ActionDone { action: id.clone(), note: "by hand".into() },
            ] {
                e.assert_buzzed(from.clone(), cmd);
            }
        }
        for cmd in [
            Command::ActionRetry { action: id.clone() },
            Command::ActionDrop { action: id.clone() },
            Command::ActionDone { action: id.clone(), note: "by hand".into() },
        ] {
            let mut copy = clone_engine(&e);
            copy.assert_ok(op(), cmd);
        }
    }
}

#[test]
fn only_the_operator_approves_a_visual_outline_or_plan() {
    for outline_approved in [false, true] {
        let (mut e, ask) = brief_engine(true, outline_approved);
        for from in [app_orch(), other_orch(), agent("app-1/builder")] {
            e.assert_buzzed(from, Command::Approve { card: CARD.into(), ask: Some(ask.clone()) });
        }
        e.assert_ok(op(), Command::Approve { card: CARD.into(), ask: Some(ask) });
        if outline_approved {
            assert_eq!(e.state.cards[CARD].stage, Stage::Build);
        } else {
            assert!(e.records("outline.approved").next().is_some());
        }
    }
}

#[test]
fn a_non_visual_outline_is_approved_only_by_its_projects_orchestrator_or_the_operator() {
    let (mut e, ask) = brief_engine(false, false);
    for from in [other_orch(), agent("app-1/builder"), agent("app-1/researcher-1")] {
        e.assert_buzzed(from, Command::Approve { card: CARD.into(), ask: Some(ask.clone()) });
    }
    let mut closed = clone_engine(&e);
    let mut ask_rec = closed.state.asks[ask.as_str()].clone();
    ask_rec.close();
    closed.state.commit(&[Change::PutAsk(ask_rec)]);
    closed.assert_buzzed(app_orch(), Command::Approve { card: CARD.into(), ask: Some(ask.clone()) });

    for from in [app_orch(), op()] {
        let mut copy = clone_engine(&e);
        copy.assert_ok(from, Command::Approve { card: CARD.into(), ask: Some(ask.clone()) });
        assert!(copy.records("outline.approved").next().is_some());
    }
}

#[test]
fn an_approval_naming_a_replaced_ask_is_refused() {
    let (mut e, old_ask) = brief_engine(false, false);
    let mut closed = e.state.asks[old_ask.as_str()].clone();
    closed.close();
    e.state.commit(&[Change::PutAsk(closed)]);
    let new_ask = AskId::new(format!("{CARD}/approve-brief/2"));
    put_ask(&mut e, new_ask.as_str(), CARD, Some(CARD), AskKind::ApproveBrief, Color::Yellow, Some("app-1/builder"));

    for from in [op(), app_orch()] {
        e.assert_refused(from, Command::Approve { card: CARD.into(), ask: Some(old_ask.clone()) });
        assert!(e.state.asks[new_ask.as_str()].open);
        assert_eq!(e.state.cards[CARD].stage, Stage::Brief);
        assert!(e.state.cards[CARD].approval.is_none());
    }
    for from in [op(), app_orch()] {
        let mut copy = clone_engine(&e);
        copy.assert_ok(from, Command::Approve { card: CARD.into(), ask: Some(new_ask.clone()) });
        assert!(copy.records("outline.approved").next().is_some());
    }
}

#[test]
fn words_in_a_room_never_approve_anything() {
    let say = |kind| Command::Say {
        place: CARD.into(),
        to: None,
        text: "yes".into(),
        images: None,
        kind,
        delivery: None,
        ask: None,
        choice: None,
    };

    for (visual, from, kind, withdraws) in [
        (true, op(), None, true),
        (true, app_orch(), Some(MessageIntent::Request), false),
        (false, op(), None, true),
        (false, app_orch(), Some(MessageIntent::Request), true),
        (false, other_orch(), Some(MessageIntent::Request), false),
        (false, agent("app-1/builder"), Some(MessageIntent::Update), false),
    ] {
        let (mut e, ask) = brief_engine(visual, false);
        e.assert_ok(from, say(kind));
        assert!(e.state.cards[CARD].approval.is_none());
        assert_eq!(e.state.cards[CARD].stage, Stage::Brief);
        assert!(e.records("outline.approved").next().is_none());
        assert!(e.records("brief.approved").next().is_none());
        assert_eq!(!e.state.asks[ask.as_str()].open, withdraws);
        assert_eq!(e.state.cards[CARD].draft.is_none(), withdraws);
    }
}

#[test]
fn an_open_work_question_is_closed_only_by_the_operator_or_its_projects_orchestrator() {
    let (mut e, approve_ask) = brief_engine(false, false);
    let q = raise_work_question(&mut e, "app-1/builder");
    assert!(!e.state.asks[approve_ask.as_str()].open);
    assert!(e.state.cards[CARD].draft.is_none());
    assert!(e.state.asks[q.as_str()].given);
    let answer = |ask: Option<AskId>, kind| Command::Say {
        place: CARD.into(),
        to: Some("builder".into()),
        text: "go ahead".into(),
        images: None,
        kind,
        delivery: None,
        ask,
        choice: None,
    };

    for from in [other_orch(), agent("app-1/builder"), agent("app-1/researcher-1")] {
        e.assert_buzzed(from, Command::Ack { ask: q.clone() });
    }
    e.assert_refused(agent("app-1/builder"), answer(Some(q.clone()), Some(MessageIntent::Update)));
    e.assert_refused(other_orch(), answer(Some(q.clone()), None));

    for from in [op(), app_orch()] {
        e.assert_ok(from.clone(), answer(None, None));
        assert!(e.state.asks[q.as_str()].open);

        let mut acked = clone_engine(&e);
        acked.assert_ok(from.clone(), Command::Ack { ask: q.clone() });
        assert!(!acked.state.asks[q.as_str()].open);

        let mut replied = clone_engine(&e);
        replied.assert_ok(from, answer(Some(q.clone()), None));
        assert!(!replied.state.asks[q.as_str()].open);
    }
}

#[test]
fn no_seat_clears_an_alarm() {
    let mut e = Engine::local().with_project("other");
    put_card(&mut e, CARD, "app", Mode::Full, Stage::Build);
    put_card(&mut e, OTHER_CARD, "app", Mode::Full, Stage::Build);
    put_agent(&mut e, "app-1/builder", Role::Builder, CARD, None);
    put_agent(&mut e, "app-2/builder", Role::Builder, OTHER_CARD, None);
    let alarm = AskId::new(format!("{CARD}/alarm/1"));
    put_ask(&mut e, alarm.as_str(), CARD, Some(CARD), AskKind::Alarm, Color::Red, None);

    for from in [agent("app-1/builder"), agent("app-2/builder")] {
        e.assert_buzzed(from, Command::Ack { ask: alarm.clone() });
    }
    for from in [op(), app_orch(), other_orch()] {
        let mut copy = clone_engine(&e);
        copy.assert_ok(from, Command::Ack { ask: alarm.clone() });
        assert!(!copy.state.asks[alarm.as_str()].open);
    }
}

#[test]
fn seats_stop_and_resume_only_their_children_and_orchestrators_only_cards() {
    let mut e = Engine::local().with_project("other");
    put_card(&mut e, CARD, "app", Mode::Full, Stage::Build);
    put_card(&mut e, OTHER_CARD, "app", Mode::Full, Stage::Build);
    put_agent(&mut e, "app-1/builder", Role::Builder, CARD, None);
    put_agent(&mut e, "app-1/researcher-1", Role::Researcher, "app-1/researcher-1/dm", Some("app-1/builder"));
    put_agent(&mut e, "app-2/builder", Role::Builder, OTHER_CARD, None);

    for stopping in [true, false] {
        let card_cmd = || {
            if stopping {
                Command::Stop { card: Some(CARD.into()), agent: None }
            } else {
                Command::Resume { card: Some(CARD.into()), agent: None }
            }
        };
        let agent_cmd = |target: &str| {
            if stopping {
                Command::Stop { card: None, agent: Some(target.into()) }
            } else {
                Command::Resume { card: None, agent: Some(target.into()) }
            }
        };

        for from in [agent("app-1/builder"), agent("app-1/researcher-1"), agent("app-2/builder")] {
            e.assert_buzzed(from, card_cmd());
        }
        for from in [op(), app_orch(), other_orch()] {
            let mut copy = clone_engine(&e);
            copy.assert_ok(from, card_cmd());
        }

        for from in [app_orch(), other_orch(), agent("app-2/builder"), agent("app-1/researcher-1")] {
            e.assert_buzzed(from, agent_cmd("app-1/researcher-1"));
        }
        e.assert_buzzed(agent("app-1/builder"), agent_cmd("app-1/builder"));
        for from in [agent("app-1/builder"), op()] {
            let mut copy = clone_engine(&e);
            copy.assert_ok(from, agent_cmd("app-1/researcher-1"));
        }

        // Unknown agent is the handler's own refusal rather than a buzz refusal.
        e.assert_refused(agent("app-1/builder"), agent_cmd("app-1/researcher-9"));
    }
}

#[test]
fn only_a_cards_own_builder_or_foreman_spawns_on_it() {
    let mut e = Engine::local().with_project("other").with_scores();
    put_card(&mut e, CARD, "app", Mode::Full, Stage::Build);
    put_card(&mut e, OTHER_CARD, "app", Mode::Full, Stage::Build);
    put_card(&mut e, REV, "app", Mode::Review, Stage::Review);
    put_agent(&mut e, "app-1/builder", Role::Builder, CARD, None);
    put_agent(&mut e, "app-2/builder", Role::Builder, OTHER_CARD, None);
    put_agent(&mut e, &format!("{REV}/foreman"), Role::Foreman, REV, None);

    let full_spawn = Command::Spawn {
        card: CARD.into(),
        role: Role::Researcher,
        task: "check".into(),
        difficulty: "code=2.0".into(),
        topic: None,
    };
    for from in
        [op(), app_orch(), other_orch(), agent("app-2/builder"), agent("app-2/foreman"), agent("app-1/researcher-1")]
    {
        e.assert_buzzed(from, full_spawn.clone());
    }
    e.assert_ok(agent("app-1/builder"), full_spawn);

    let rev_spawn = Command::Spawn {
        card: REV.into(),
        role: Role::Reviewer,
        task: "review".into(),
        difficulty: "correctness=2.0".into(),
        topic: Some("correctness".into()),
    };
    for from in [op(), app_orch(), other_orch(), agent("app-1/builder"), agent(&format!("{REV}/reviewer-1"))] {
        e.assert_buzzed(from, rev_spawn.clone());
    }
    e.assert_ok(agent(&format!("{REV}/foreman")), rev_spawn);
}

#[test]
fn settings_and_web_key_are_the_operators_and_pick_follows_project_and_account() {
    let mut e = Engine::local().with_project("other");
    put_card(&mut e, CARD, "app", Mode::Full, Stage::Build);
    put_agent(&mut e, "app-1/builder", Role::Builder, CARD, None);
    for name in ["alpha", "beta"] {
        e.config
            .pools
            .insert(name.into(), PoolConfig { cli: Some(Cli::Claude), monthly: Some(1), ..Default::default() });
    }
    let mut a = e.state.agents["app-1/builder"].clone();
    a.choice = Some(mork_types::state::Choice {
        cli: Cli::Claude,
        account: Some("alpha".into()),
        model: "claude-sonnet-5-6".into(),
        effort: mork_types::config::Effort::Medium,
        by: "engine".into(),
    });
    e.state.commit(&[Change::PutAgent(a)]);

    let change =
        mork_types::config::view::ConfigChange { section: "mork".into(), project: None, fields: Default::default() };
    for cmd in [
        Command::Config {},
        Command::ConfigChange { change },
        Command::Tunnel { name: "web".into(), open: true },
        Command::WebKey {},
    ] {
        for from in [app_orch(), other_orch(), agent("app-1/builder")] {
            e.assert_buzzed(from, cmd.clone());
        }
        // Core delegates settings and web.key to the engine, so the operator is Refused rather than Buzz.
        e.assert_refused(op(), cmd);
    }

    let pick = |account: Option<&str>| Command::Pick {
        agent: "app-1/builder".into(),
        model: Some("claude-sonnet-5-6".into()),
        effort: Some("high".into()),
        cli: Some("claude".into()),
        account: account.map(str::to_owned),
    };
    for from in [other_orch(), agent("app-1/builder"), Sender::Pa] {
        e.assert_buzzed(from, pick(None));
    }
    for from in [op(), app_orch()] {
        let mut copy = clone_engine(&e);
        copy.assert_ok(from, pick(None));
    }
    for from in [app_orch(), other_orch(), agent("app-1/builder")] {
        e.assert_buzzed(from, pick(Some("beta")));
    }
    e.assert_ok(op(), pick(Some("beta")));
}

#[test]
fn memory_edits_and_dream_note_deletions_stay_within_sender_and_project() {
    let mut e = Engine::local().with_project("other");
    set_mork_project(&mut e, Some("app"));
    put_card(&mut e, CARD, "app", Mode::Full, Stage::Build);
    put_agent(&mut e, "app-1/builder", Role::Builder, CARD, None);
    let mut dream = put_card(&mut e, DREAM, "app", Mode::Report, Stage::Report);
    dream.lookback = Some(Run {
        read: Read::Dream,
        from: None,
        since_ms: None,
        ended_since_ms: None,
        through: None,
        inputs: None,
        trigger: Default::default(),
        pool: None,
        at_start: None,
        own_edits: 0,
        changed: Default::default(),
        unread: vec![],
    });
    e.state.commit(&[Change::PutCard(Box::new(dream))]);
    put_agent(&mut e, &format!("{DREAM}/foreman"), Role::Foreman, DREAM, None);
    for memory in ["app", "other", GENERAL] {
        put_memory(&mut e, memory, "existing");
    }
    put_note(&mut e, 1, "app", NoteWhat::Lesson { text: "lesson".into() });
    put_note(&mut e, 2, "app", NoteWhat::Feedback { text: "feedback".into() });
    put_note(&mut e, 3, "other", NoteWhat::Lesson { text: "other lesson".into() });

    let write = |memory: &str| Command::MemoryWrite {
        memory: memory.into(),
        name: "note-slug".into(),
        description: "one line".into(),
        text: "contents".into(),
        new: None,
    };
    let delete = |memory: &str| Command::MemoryDelete { memory: memory.into(), name: "existing".into() };
    let ops = |memory: &str| [write(memory), delete(memory)];

    for cmd in ops("app") {
        e.assert_buzzed(agent("app-1/builder"), cmd);
    }
    for memory in ["app", "other", GENERAL] {
        for cmd in ops(memory) {
            let mut copy = clone_engine(&e);
            copy.assert_ok(op(), cmd);
        }
    }
    for (from, ok, denied) in [
        (app_orch(), vec!["app", GENERAL], vec!["other"]),
        (other_orch(), vec!["other"], vec!["app", GENERAL]),
        (agent(&format!("{DREAM}/foreman")), vec!["app"], vec!["other", GENERAL]),
    ] {
        for memory in ok {
            for cmd in ops(memory) {
                let mut copy = clone_engine(&e);
                copy.assert_ok(from.clone(), cmd);
            }
        }
        for memory in denied {
            for cmd in ops(memory) {
                e.assert_buzzed(from.clone(), cmd);
            }
        }
    }

    let mut no_mork = clone_engine(&e);
    set_mork_project(&mut no_mork, None);
    for cmd in ops(GENERAL) {
        no_mork.assert_buzzed(app_orch(), cmd);
    }

    let mut closing = clone_engine(&e);
    let mut b = closing.state.agents["app-1/builder"].clone();
    b.retiring = Some(Retiring { remove: false, asked: true, resumed: false });
    closing.state.commit(&[Change::PutAgent(b)]);
    for cmd in ops("app") {
        let mut copy = clone_engine(&closing);
        copy.assert_ok(agent("app-1/builder"), cmd);
    }
    for memory in ["other", GENERAL] {
        for cmd in ops(memory) {
            closing.assert_buzzed(agent("app-1/builder"), cmd);
        }
    }
    let mut resumed = clone_engine(&closing);
    let mut b = resumed.state.agents["app-1/builder"].clone();
    b.retiring = Some(Retiring { remove: false, asked: true, resumed: true });
    resumed.state.commit(&[Change::PutAgent(b)]);
    for cmd in ops("app") {
        resumed.assert_buzzed(agent("app-1/builder"), cmd);
    }

    let del_note = |project: &str, id: &str| Command::NotesDelete { project: project.into(), ids: vec![id.into()] };
    e.assert_buzzed(agent("app-1/builder"), del_note("app", "1"));
    closing.assert_buzzed(agent("app-1/builder"), del_note("app", "1"));
    e.assert_buzzed(agent(&format!("{DREAM}/foreman")), del_note("other", "3"));
    e.assert_refused(agent(&format!("{DREAM}/foreman")), del_note("app", "2"));
    for from in [agent(&format!("{DREAM}/foreman")), op(), app_orch(), other_orch()] {
        let mut copy = clone_engine(&e);
        copy.assert_ok(from, del_note("app", "1"));
    }
}

#[test]
fn triage_and_finding_resolutions_stay_within_their_senders() {
    let mut tri = triage_engine(true, true);
    let triage_cmd = Command::Triage { card: CARD.into(), fix: vec![], decline: vec!["1".into()], builder: vec![] };
    for from in
        [other_orch(), agent("app-1/builder"), agent(&format!("{REV}/foreman")), agent(&format!("{REV}/reviewer-1"))]
    {
        tri.assert_buzzed(from, triage_cmd.clone());
    }
    for from in [app_orch(), op()] {
        let mut copy = clone_engine(&tri);
        copy.assert_ok(from, triage_cmd.clone());
    }
    triage_engine(false, true).assert_buzzed(app_orch(), triage_cmd.clone());
    triage_engine(true, false).assert_buzzed(app_orch(), triage_cmd);

    let mut branch = finding_engine(REV, Some(CARD), None);
    let mut other_rc = put_card(&mut branch, OTHER_REV, "app", Mode::Review, Stage::Review);
    other_rc.head = Some(HEAD.into());
    other_rc.review = Some(Box::new(Review {
        of: Some(OTHER_CARD.into()),
        rounds: vec![round(1, "c1", Some(ReviewVerdict::Failed), Some(1), vec![1])],
        raised: vec![raised(1, 1, "reviewer-1", None)],
        ..Review::default()
    }));
    branch.state.commit(&[Change::PutCard(Box::new(other_rc))]);

    let fixed = |card: &str, n| Command::Resolve { card: card.into(), n, declined: None, dropped: None };
    let drop = |card: &str, n| Command::Resolve { card: card.into(), n, declined: None, dropped: Some("drop".into()) };
    let decline = |card: &str, n| Command::Resolve { card: card.into(), n, declined: Some(true), dropped: None };

    for from in [agent(&format!("{REV}/reviewer-2")), agent(&format!("{REV}/foreman")), agent("app-1/builder")] {
        branch.assert_buzzed(from, fixed(REV, 1));
    }
    for from in [op(), app_orch(), other_orch(), agent(&format!("{REV}/reviewer-1"))] {
        let mut copy = clone_engine(&branch);
        copy.assert_ok(from, fixed(REV, 1));
    }

    // Outside the current round turn, otherwise authorized seats are refused without effects.
    let mut idle_r1 = clone_engine(&branch);
    set_idle(&mut idle_r1, &format!("{REV}/reviewer-1"));
    idle_r1.assert_refused(agent(&format!("{REV}/reviewer-1")), fixed(REV, 1));
    let mut wrong_head = clone_engine(&branch);
    attach_working_job(&mut wrong_head, &format!("{REV}/reviewer-1"), "c1", 11);
    wrong_head.assert_refused(agent(&format!("{REV}/reviewer-1")), fixed(REV, 1));
    let mut stale_seen = clone_engine(&branch);
    attach_working_job(&mut stale_seen, &format!("{REV}/reviewer-1"), "c2", 10);
    stale_seen.assert_refused(agent(&format!("{REV}/reviewer-1")), fixed(REV, 1));
    let mut no_open_round = clone_engine(&branch);
    let mut rc = no_open_round.state.cards[REV].clone();
    rc.review.as_deref_mut().unwrap().rounds.pop();
    no_open_round.state.commit(&[Change::PutCard(Box::new(rc))]);
    no_open_round.assert_refused(agent(&format!("{REV}/reviewer-1")), fixed(REV, 1));

    // Branch foreman drops only a reviewer's earlier-round finding; PR foreman and builder cannot.
    branch.assert_buzzed(agent(&format!("{REV}/foreman")), drop(REV, 2));
    branch.assert_buzzed(agent("app-1/builder"), drop(REV, 1));
    let mut idle_foreman = clone_engine(&branch);
    set_idle(&mut idle_foreman, &format!("{REV}/foreman"));
    idle_foreman.assert_refused(agent(&format!("{REV}/foreman")), drop(REV, 1));
    let mut drop_ok = clone_engine(&branch);
    drop_ok.assert_ok(agent(&format!("{REV}/foreman")), drop(REV, 1));

    // Ordinary failed round: builder declines its own linked review, never another card's.
    branch.assert_buzzed(agent("app-1/builder"), decline(OTHER_REV, 1));
    branch.assert_buzzed(agent(&format!("{REV}/reviewer-2")), decline(REV, 1));
    let mut decline_ok = clone_engine(&branch);
    decline_ok.assert_ok(agent("app-1/builder"), decline(REV, 1));

    let mut pr = finding_engine(PR_REV, None, Some(7));
    pr.assert_buzzed(agent(&format!("{PR_REV}/foreman")), drop(PR_REV, 1));
    let answer = Command::Answer { card: PR_REV.into(), n: 1, text: "still holds".into() };
    for from in [agent(&format!("{PR_REV}/reviewer-2")), agent(&format!("{PR_REV}/foreman")), agent("app-1/builder")] {
        pr.assert_buzzed(from, answer.clone());
    }
    let mut idle_pr_r1 = clone_engine(&pr);
    set_idle(&mut idle_pr_r1, &format!("{PR_REV}/reviewer-1"));
    idle_pr_r1.assert_refused(agent(&format!("{PR_REV}/reviewer-1")), answer.clone());
    for from in [op(), app_orch(), other_orch(), agent(&format!("{PR_REV}/reviewer-1"))] {
        let mut copy = clone_engine(&pr);
        copy.assert_ok(from, answer.clone());
    }
}

#[test]
fn only_named_senders_send_a_card_back_to_brief_or_control_its_preview() {
    let mut e = Engine::local().with_project("other");
    e.config.projects.get_mut("app").unwrap().preview = Some("serve".into());
    approved_full_card(&mut e, false);
    put_card(&mut e, OTHER_CARD, "app", Mode::Full, Stage::Build);
    put_agent(&mut e, "app-2/builder", Role::Builder, OTHER_CARD, None);

    let brief_cmd = Command::Brief { card: CARD.into(), words: None };
    for from in [other_orch(), agent("app-2/builder"), agent("app-1/researcher-1")] {
        e.assert_buzzed(from, brief_cmd.clone());
    }
    for from in [op(), app_orch(), agent("app-1/builder")] {
        let mut copy = clone_engine(&e);
        copy.assert_ok(from, brief_cmd.clone());
        assert_eq!(copy.state.cards[CARD].stage, Stage::Brief);
    }

    for cmd in [
        Command::Preview { card: CARD.into(), action: Some("start".into()) },
        Command::Preview { card: CARD.into(), action: Some("stop".into()) },
        Command::Demo { card: CARD.into() },
    ] {
        for from in [app_orch(), other_orch(), agent("app-1/builder"), agent("app-2/builder")] {
            e.assert_buzzed(from, cmd.clone());
        }
        let mut copy = clone_engine(&e);
        copy.assert_ok(op(), cmd);
    }

    for action in [Some("restart".into()), None] {
        let cmd = Command::Preview { card: CARD.into(), action };
        for from in [app_orch(), other_orch(), agent("app-2/builder"), agent("app-1/researcher-1")] {
            e.assert_buzzed(from, cmd.clone());
        }
        let mut op_copy = clone_engine(&e);
        op_copy.assert_ok(op(), cmd.clone());
        assert!(op_copy.state.cards[CARD].preview);

        // Builder cannot turn on a preview that is off, and restarts one that is on.
        e.assert_refused(agent("app-1/builder"), cmd.clone());
        let mut on = clone_engine(&e);
        let mut c = on.state.cards[CARD].clone();
        c.preview = true;
        on.state.commit(&[Change::PutCard(Box::new(c))]);
        on.assert_ok(agent("app-1/builder"), cmd);
    }
}

#[test]
fn only_the_operator_starts_lookbacks_sets_visual_gives_asks_and_requests_reviews() {
    let mut e = Engine::local().with_project("other").with_scores();
    put_card(&mut e, CARD, "app", Mode::Full, Stage::Build);
    let ask = AskId::new(format!("{CARD}/error/1"));
    put_ask(&mut e, ask.as_str(), CARD, Some(CARD), AskKind::Error, Color::Red, None);
    let cmds = [
        Command::Lookback { project: "app".into(), read: Some("pulse".into()) },
        Command::Visual { card: CARD.into(), off: None },
        Command::Give { ask: ask.clone() },
        Command::Opinion { ask: ask.clone() },
        Command::OrchestratorReview { section: ReviewSection::Notes, target: "app".into() },
    ];
    for cmd in &cmds {
        for from in [app_orch(), other_orch(), agent("app-1/builder"), Sender::Pa] {
            e.assert_buzzed(from, cmd.clone());
        }
    }
    let mut lookback = clone_engine(&e);
    lookback.assert_ok(op(), cmds[0].clone());
    assert!(lookback.state.cards.values().any(|c| c.lookback.is_some()));

    let mut visual = clone_engine(&e);
    visual.assert_ok(op(), cmds[1].clone());
    assert!(visual.state.cards[CARD].visual);

    let mut give = clone_engine(&e);
    give.assert_ok(op(), cmds[2].clone());
    assert!(give.state.asks[ask.as_str()].given);

    let mut opinion = clone_engine(&e);
    opinion.assert_ok(op(), cmds[3].clone());
    assert!(opinion.records("opinion").next().is_some());
    assert!(!opinion.state.asks[ask.as_str()].given);

    let mut review = clone_engine(&e);
    review.assert_ok(op(), cmds[4].clone());
    assert!(review.records("orchestrator.review").next().is_some());
}

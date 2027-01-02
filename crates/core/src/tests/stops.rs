use super::*;
use crate::decide::Intent;
use mork_types::state::{AgentStatus, Retiring, Settlement};

fn stop_card(e: &mut Engine) -> Decision {
    e.send(Event::Command { from: Sender::Operator, cmd: Command::Stop { card: Some(CARD.into()), agent: None } })
}

fn open_ask(e: &Engine, kind: AskKind, agent: &str) {
    let ask = only(e.state.asks.values().filter(|a| a.open && a.kind == kind && a.agent.as_deref() == Some(agent)));
    assert_eq!(ask.color, Color::Red);
}

#[test]
fn cut_turn_holds_agent_and_message_waits_until_resume_reruns_cut_turn_first() {
    let mut e = Engine::seat_engine();
    e.say("researcher-1", "TASK-ONE");
    let id = e.start_turn(R1);
    e.send(Event::JobEnded {
        id,
        end: JobEnd::Cut { session: SessionSeen { started: true, ..Default::default() }, lost: None },
    });
    open_ask(&e, AskKind::Cut, R1);
    assert_eq!(e.state.agents[R1].status, AgentStatus::Cut);
    assert!(e.state.agents[R1].owed.is_none());
    assert!(e.due().is_empty());

    e.say("researcher-1", "M-LATER");
    assert_eq!(e.state.agents[R1].status, AgentStatus::Cut);
    assert!(e.state.agents[R1].owed.is_none());
    assert!(e.state.agents[R1].wake_after);
    assert!(e.due().is_empty());
    open_ask(&e, AskKind::Cut, R1);

    let mut via_card = clone_engine(&e);
    via_card.resume(CARD);
    assert!(!via_card.state.asks.values().any(|a| a.open && a.kind == AskKind::Cut));
    assert_eq!(via_card.due(), vec![R1]);
    assert_eq!(via_card.token_count(R1, "TASK-ONE"), 1);
    assert_eq!(via_card.token_count(R1, "M-LATER"), 0);

    e.operator(Command::Resume { card: None, agent: Some(R1.into()) });
    assert!(!e.state.asks.values().any(|a| a.open && a.kind == AskKind::Cut));
    assert_eq!(e.due(), vec![R1]);
    assert_eq!(e.token_count(R1, "TASK-ONE"), 1);
    assert_eq!(e.token_count(R1, "M-LATER"), 0);

    let rerun = e.start_turn(R1);
    e.end_reply(rerun, "reported", false, vec![]);
    assert_eq!(e.due(), vec![R1]);
    assert_eq!(e.token_count(R1, "M-LATER"), 1);
    assert_eq!(e.token_count(R1, "TASK-ONE"), 0);

    let later = e.start_turn(R1);
    e.end_reply(later, "reported", false, vec![]);
    assert!(e.state.agents[R1].owed.is_none() && !e.due().contains(&R1.to_owned()));
}

#[test]
fn failed_turn_raises_error_ask_and_resume_or_message_gives_news_once() {
    let mut e = Engine::seat_engine();
    e.say("researcher-1", "TASK-ONE");
    let id = e.start_turn(R1);
    e.send(Event::JobEnded { id, end: JobEnd::Failed { words: "boom".into() } });
    open_ask(&e, AskKind::Error, R1);
    assert!(matches!(e.state.agents[R1].status, AgentStatus::Error { .. }));
    assert!(e.due().is_empty());

    let mut via_msg = clone_engine(&e);
    via_msg.say("researcher-1", "M-AFTER");
    assert_eq!(via_msg.due(), vec![R1]);
    assert_eq!(via_msg.token_count(R1, "TASK-ONE"), 1);
    assert_eq!(via_msg.token_count(R1, "M-AFTER"), 1);
    let msg_turn = via_msg.start_turn(R1);
    via_msg.end_reply(msg_turn, "reported", false, vec![]);
    assert!(via_msg.state.agents[R1].owed.is_none() && !via_msg.due().contains(&R1.to_owned()));

    let mut via_card = clone_engine(&e);
    via_card.resume(CARD);
    assert!(!via_card.state.asks.values().any(|a| a.open && a.kind == AskKind::Error));
    assert_eq!(via_card.due(), vec![R1]);
    assert_eq!(via_card.token_count(R1, "TASK-ONE"), 1);

    e.operator(Command::Resume { card: None, agent: Some(R1.into()) });
    assert_eq!(e.due(), vec![R1]);
    assert_eq!(e.token_count(R1, "TASK-ONE"), 1);
    let rerun = e.start_turn(R1);
    e.end_reply(rerun, "reported", false, vec![]);
    assert!(e.state.agents[R1].owed.is_none() && !e.due().contains(&R1.to_owned()));
}

#[test]
fn stopping_card_pauses_agents_stops_jobs_drops_replies_and_keeps_head_save() {
    let mut e = Engine::seat_engine();
    put_agent(&mut e, R2, Role::Researcher, "app-1/researcher-2/dm", Some(BUILDER));
    let mut closing = e.state.agents[R2].clone();
    closing.choice = e.state.agents[R1].choice.clone();
    closing.session_started = true;
    closing.last_turn_ms = Some(e.now);
    closing.owed = Some(Owed::Survey);
    closing.retiring = Some(Retiring { remove: true, asked: false, resumed: false });
    e.state.commit(&[Change::PutAgent(closing)]);
    e.container(CARD, "researcher-2", Some(BASE));

    e.say("builder", "B-ONE");
    e.say("researcher-1", "R-ONE");
    assert!(e.due().contains(&R2.to_owned()));
    let b_job = e.start_turn(BUILDER);
    let r_job = e.start_turn(R1);
    let c_job = e.start_turn(R2);
    assert!(e.state.jobs[&b_job].checkout_writer);
    assert!(e.state.agents[R2].retiring.as_ref().is_some_and(|r| r.remove && r.asked && !r.resumed));

    let move_act = Action {
        id: "act-move".into(),
        what: ActionWhat::MoveBase {
            card: CARD.into(),
            project: "app".into(),
            base: "main".into(),
            from: BASE.into(),
            target: HEAD.into(),
        },
        key: "move".into(),
        status: ActionStatus::Pending,
        result: None,
        words: None,
        attempts: 0,
        created_ms: e.now,
        done_ms: None,
        cancelled: false,
        door: None,
        unwritten: None,
        withdrawn: false,
    };
    let (card, commit, on) = (CARD.into(), HEAD.into(), BASE.into());
    let run = Purpose::TrainRun { card, commit, on, clone: 0, checks: true, test: None };
    e.state.commit(&[Change::PutAction(Box::new(move_act)), Change::PutOwedWork(run)]);

    let d = stop_card(&mut e);
    assert!(e.state.cards[CARD].paused);
    assert!(e.state.agents[BUILDER].paused);
    assert!(e.state.agents[R1].paused);
    assert!(!e.state.agents[R2].paused);
    assert!(d.intents.contains(&Intent::StopJob { id: b_job.clone() }));
    assert!(d.intents.contains(&Intent::StopJob { id: r_job.clone() }));
    assert!(!d.intents.contains(&Intent::StopJob { id: c_job.clone() }));
    assert!(e.state.jobs[&b_job].stop_requested);
    assert!(e.state.jobs[&r_job].stop_requested);
    assert!(!e.state.jobs[&c_job].stop_requested);
    assert!(e.state.actions["act-move"].cancelled);
    assert!(e.state.owed_work.is_empty());

    e.end_reply(r_job.clone(), "blocked", true, vec![]);
    assert_eq!(e.state.jobs[&r_job].settled, Some(Settlement::Stopped));
    assert!(!e.state.asks.values().any(|a| a.open && a.kind == AskKind::Blocked));
    assert!(!e.state.messages.iter().any(|m| m.hand.is_some()));

    e.send(Event::JobEnded { id: b_job, end: JobEnd::Stopped });
    assert!(matches!(e.work(CARD), Purpose::Bundle { base_in: None, refresh: None, .. }));
}

#[test]
fn stopping_one_agent_leaves_the_cards_other_agents_running() {
    let mut e = Engine::seat_engine();
    e.say("builder", "B-ONE");
    e.say("researcher-1", "TASK-ONE");
    let b_job = e.start_turn(BUILDER);
    let r_job = e.start_turn(R1);

    let d =
        e.send(Event::Command { from: Sender::Operator, cmd: Command::Stop { card: None, agent: Some(R1.into()) } });
    assert_eq!(d.intents, vec![Intent::StopJob { id: r_job.clone() }]);
    assert!(!e.state.cards[CARD].paused);
    assert!(e.state.agents[R1].paused);
    assert!(e.state.jobs[&r_job].stop_requested);
    assert!(!e.state.agents[BUILDER].paused);
    assert!(!e.state.jobs[&b_job].stop_requested);

    e.end_reply(b_job.clone(), "working", false, vec![]);
    assert_eq!(e.state.jobs[&b_job].settled, Some(Settlement::Applied));

    e.send(Event::JobEnded { id: r_job, end: JobEnd::Stopped });
    e.operator(Command::Resume { card: None, agent: Some(R1.into()) });
    assert_eq!(e.due(), vec![R1]);
    assert_eq!(e.token_count(R1, "TASK-ONE"), 1);
    let replay = e.start_turn(R1);
    e.end_reply(replay, "reported", false, vec![]);
    assert!(e.state.agents[R1].owed.is_none() && !e.state.agents[R1].wake_after && !e.due().contains(&R1.to_owned()));
}

fn assert_stop_requested(d: &Decision, e: &Engine, job: &JobId) {
    assert!(d.intents.contains(&Intent::StopJob { id: job.clone() }));
    assert!(e.state.jobs[job].stop_requested);
}

#[test]
fn resuming_a_card_saves_its_head_first_and_verifies_it_again() {
    for suite in [false, true] {
        let mut e = Engine::local().with_suite();
        e.submit(CARD, HEAD, BASE);
        e.fetch(BASE);
        e.candidate(CARD, HEAD, BASE, HEAD, HEAD);
        if suite {
            e.candidate_checks(CARD, HEAD, HEAD, IMAGE, 0);
        }
        let Purpose::TrainRun { clone: old, checks, .. } = e.work(CARD).clone() else { panic!("no run is owed") };
        assert_eq!(checks, !suite);
        let run = e.start_job(CARD);
        let d = stop_card(&mut e);
        assert_stop_requested(&d, &e, &run);

        let mut early = clone_engine(&e);
        early.resume(CARD);
        assert!(!early.pending().any(|a| matches!(a.what, ActionWhat::Fetch { .. })));
        early.send(Event::JobEnded { id: run.clone(), end: JobEnd::Stopped });
        e.send(Event::JobEnded { id: run, end: JobEnd::Stopped });
        e.resume(CARD);
        for mut e in [early, e] {
            assert!(e.state.cards[CARD].failed_job.is_none());
            assert!(matches!(e.state.cards[CARD].landing, Some(mork_types::landing::Landing::Fetch { .. })));
            e.now += 1;
            e.fetch(BASE);
            e.send(Event::Tick);
            assert!(matches!(
                e.work(CARD),
                Purpose::Candidate { head, on, clone, .. } if head == HEAD && on == BASE && *clone != old
            ));
        }
    }

    let mut e = Engine::local();
    e.submit(CARD, HEAD, BASE);
    e.checked(CARD, (HEAD, HEAD), BASE, 1);
    e.import(BASE);
    assert_eq!(e.state.cards[CARD].stage, Stage::Build);
    let mut b = e.state.agents[BUILDER].clone();
    b.owed = Some(Owed::Wake);
    e.state.commit(&[Change::PutAgent(b)]);
    e.turn(BUILDER, "built", vec![]);
    let bundle = e.start_job(CARD);
    let d = stop_card(&mut e);
    assert_stop_requested(&d, &e, &bundle);
    e.send(Event::JobEnded { id: bundle, end: JobEnd::Stopped });
    e.resume(CARD);
    assert!(matches!(e.work(CARD), Purpose::Bundle { base_in: None, refresh: None, .. }));
    e.send(Event::Tick);
    assert!(matches!(e.work(CARD), Purpose::Bundle { base_in: None, refresh: None, .. }));
    e.capture_head(CARD, "second", BASE, "second");
    e.fetch(BASE);
    e.send(Event::Tick);
    assert!(matches!(e.work(CARD), Purpose::Candidate { head, .. } if head == "second"));

    let mut e = Engine::local();
    e.config.projects.get_mut("app").unwrap().slots = 1;
    for card in ["app-2", CARD] {
        e.submit(card, HEAD, BASE);
        e.fetch(BASE);
        e.candidate(card, HEAD, BASE, HEAD, HEAD);
    }
    let other = e.start_job("app-2");
    assert!(matches!(e.state.cards[CARD].gates.slot_wait, Some(Purpose::TrainRun { checks: true, .. })));
    e.config.pools.insert("codex".into(), PoolConfig { monthly: Some(1), ..Default::default() });
    e.set_pair(BUILDER, Cli::Codex, None, 0);
    e.say("builder", "FIX-IT");
    let writer = e.start_turn(BUILDER);
    assert!(e.state.jobs[&writer].checkout_writer);
    e.end_reply(writer, "built", false, vec![]);
    let bundle = e.start_job(CARD);
    let d = stop_card(&mut e);
    assert_stop_requested(&d, &e, &bundle);
    e.finish(other, run(HEAD, HEAD, IMAGE, 0, true), vec![]);
    e.send(Event::JobEnded { id: bundle, end: JobEnd::Stopped });
    e.resume(CARD);
    assert!(matches!(e.work(CARD), Purpose::Bundle { base_in: None, refresh: None, .. }));
    assert!(e.state.cards[CARD].gates.slot_wait.is_none());
    e.send(Event::Tick);
    assert!(matches!(e.work(CARD), Purpose::Bundle { base_in: None, refresh: None, .. }));
    e.capture_head(CARD, "second", BASE, "second");
    e.fetch(BASE);
    e.send(Event::Tick);
    assert!(matches!(e.work(CARD), Purpose::Candidate { head, .. } if head == "second"));
}

fn stop_r1(e: &mut Engine) {
    e.operator(Command::Stop { card: None, agent: Some(R1.into()) });
    assert!(e.state.agents[R1].paused);
    assert_held(e);
}

// Nothing of the stopped seat starts by itself.
fn assert_held(e: &mut Engine) {
    e.send(Event::Tick);
    assert!(!e.due().contains(&R1.to_owned()));
}

fn resume_r1(e: &mut Engine) {
    e.operator(Command::Resume { card: None, agent: Some(R1.into()) });
    assert!(!e.state.agents[R1].paused);
}

// Its turn carries the task once, and leaves nothing owed.
fn finish_r1(e: &mut Engine) {
    assert_eq!(e.due(), vec![R1]);
    assert_eq!(e.token_count(R1, "TASK-ONE"), 1);
    let id = e.start_turn(R1);
    e.end_reply(id, "reported", false, vec![]);
    let a = &e.state.agents[R1];
    assert!(a.owed.is_none() && !a.wake_after && !e.due().contains(&R1.to_owned()));
}

fn end_failed(e: &mut Engine, id: JobId, words: &str) -> Decision {
    e.send(Event::JobEnded { id, end: JobEnd::Failed { words: words.into() } })
}

fn waiting_for_limit() -> (Engine, i64) {
    let mut e = Engine::seat_engine();
    e.say("researcher-1", "TASK-ONE");
    let id = e.start_turn(R1);
    let reset = e.now + 300_000;
    let session = SessionSeen { started: true, limit_reached: true, limit_reset: Some(reset), ..Default::default() };
    e.send(Event::JobEnded { id, end: JobEnd::Finished { reply: Err("limit".into()), folders: vec![], session } });
    let a = &e.state.agents[R1];
    assert!(matches!(a.status, AgentStatus::Waiting { .. }) && matches!(a.owed, Some(Owed::Retry { .. })));
    let start = a.not_before.unwrap();
    (e, start)
}

fn resumed_cut() -> Engine {
    let mut e = Engine::seat_engine();
    e.say("researcher-1", "TASK-ONE");
    let id = e.start_turn(R1);
    let session = SessionSeen { started: true, ..Default::default() };
    e.send(Event::JobEnded { id, end: JobEnd::Cut { session, lost: None } });
    resume_r1(&mut e);
    assert!(matches!(e.state.agents[R1].owed, Some(Owed::Retry { .. })));
    e
}

fn owing_correction() -> Engine {
    let mut e = Engine::seat_engine();
    e.say("researcher-1", "TASK-ONE");
    let id = e.start_turn(R1);
    e.end_reply(id, "built", false, vec![]);
    assert!(matches!(e.state.agents[R1].owed, Some(Owed::Correction { .. })));
    e
}

fn light(e: &Engine) -> mork_types::view::AgentLight {
    crate::views::status::agent_light(&e.state, &AgentKey::new(R1))
}

#[test]
fn a_seat_stopped_while_waiting_for_a_limit_waits_on_after_resume() {
    use mork_types::view::AgentLight;
    let (mut e, start) = waiting_for_limit();
    assert_eq!(light(&e), AgentLight::Waiting);
    stop_r1(&mut e);
    assert_eq!(light(&e), AgentLight::Idle);

    let mut before = clone_engine(&e);
    resume_r1(&mut before);
    assert_eq!(light(&before), AgentLight::Waiting);
    assert_eq!(before.state.agents[R1].not_before, Some(start));
    assert_held(&mut before);
    before.now = start;
    finish_r1(&mut before);

    e.now = start;
    assert_held(&mut e);
    resume_r1(&mut e);
    finish_r1(&mut e);

    let (mut unstopped, _) = waiting_for_limit();
    resume_r1(&mut unstopped);
    finish_r1(&mut unstopped);
}

#[test]
fn a_seat_stopped_after_a_failed_turn_gets_one_fresh_turn_on_resume() {
    let mut e = Engine::seat_engine();
    e.say("researcher-1", "TASK-ONE");
    let id = e.start_turn(R1);
    end_failed(&mut e, id, "boom");
    stop_r1(&mut e);
    assert_eq!(light(&e), mork_types::view::AgentLight::Error);
    resume_r1(&mut e);
    finish_r1(&mut e);
}

#[test]
fn a_seat_stopped_before_its_resumed_cut_turn_starts_still_runs_it_once() {
    let mut e = resumed_cut();
    stop_r1(&mut e);
    resume_r1(&mut e);
    assert!(e.plan(R1).unwrap().prompt.contains("cut off before it finished"));
    finish_r1(&mut e);
}

#[test]
fn a_seat_stopped_while_it_owes_a_correction_still_corrects_once() {
    let mut e = owing_correction();
    let refused = e.state.jobs.values().find(|j| j.owner.as_str() == R1).unwrap().id.clone();
    stop_r1(&mut e);
    resume_r1(&mut e);
    assert_eq!(e.due(), vec![R1]);
    assert_eq!(e.plan(R1).unwrap().corrects, Some(refused));
    let id = e.start_turn(R1);
    e.end_reply(id, "reported", false, vec![]);
    assert!(e.state.agents[R1].owed.is_none() && !e.due().contains(&R1.to_owned()));
}

#[test]
fn a_message_to_a_stopped_seat_joins_its_plain_retry_or_correction() {
    let (mut limited, start) = waiting_for_limit();
    stop_r1(&mut limited);
    limited.say("researcher-1", "M-LATER");
    assert!(!limited.state.agents[R1].paused);
    assert_held(&mut limited);
    limited.now = start;
    assert_eq!(limited.token_count(R1, "M-LATER"), 1);
    finish_r1(&mut limited);

    let mut correcting = owing_correction();
    stop_r1(&mut correcting);
    correcting.say("researcher-1", "M-LATER");
    assert_eq!(correcting.plan(R1).unwrap().corrects, None);
    assert_eq!(correcting.token_count(R1, "M-LATER"), 1);
    finish_r1(&mut correcting);
}

#[test]
fn a_message_to_a_stopped_seat_follows_its_cut_turn_and_never_joins_work_of_an_unstopped_one() {
    let mut e = resumed_cut();
    stop_r1(&mut e);
    e.say("researcher-1", "M-LATER");
    assert_eq!(e.due(), vec![R1]);
    assert_eq!((e.token_count(R1, "TASK-ONE"), e.token_count(R1, "M-LATER")), (1, 0));
    let id = e.start_turn(R1);
    e.end_reply(id, "reported", false, vec![]);
    assert_eq!(e.due(), vec![R1]);
    assert_eq!((e.token_count(R1, "TASK-ONE"), e.token_count(R1, "M-LATER")), (0, 1));

    let mut unstopped = owing_correction();
    unstopped.say("researcher-1", "M-LATER");
    assert!(unstopped.plan(R1).unwrap().corrects.is_some());

    let mut on_stopped_card = owing_correction();
    stop_card(&mut on_stopped_card);
    on_stopped_card.say("researcher-1", "M-LATER");
    assert!(on_stopped_card.state.agents[R1].paused && on_stopped_card.due().is_empty());
    on_stopped_card.resume(CARD);
    assert!(on_stopped_card.plan(R1).unwrap().corrects.is_some());
}

#[test]
fn the_same_error_after_an_agents_resume_raises_a_new_notice() {
    let mut e = Engine::seat_engine();
    e.say("researcher-1", "TASK-ONE");
    let id = e.start_turn(R1);
    end_failed(&mut e, id, "boom");
    let first = only(e.state.asks.values().filter(|a| a.open && a.kind == AskKind::Error)).id.clone();
    resume_r1(&mut e);
    assert!(!e.state.asks[&first].open);

    let id = e.start_turn(R1);
    let d = end_failed(&mut e, id, "boom");
    let again = only(e.state.asks.values().filter(|a| a.open && a.kind == AskKind::Error));
    assert_ne!(again.id, first);
    assert_eq!(again.text, e.state.asks[&first].text);
    assert!(d.intents.contains(&Intent::Notify { ask: again.id.clone() }));
}

#[test]
fn a_closing_turn_that_expires_leaves_its_stopped_seat_stopped() {
    let mut e = Engine::seat_engine();
    let mut a = e.state.agents[R1].clone();
    a.owed = Some(Owed::Lesson);
    a.retiring = Some(Retiring { remove: false, asked: false, resumed: false });
    (a.session_started, a.last_turn_ms) = (true, Some(e.now));
    e.state.commit(&[Change::PutAgent(a)]);
    e.operator(Command::Stop { card: None, agent: Some(R1.into()) });
    e.now += crate::agents::cache::CODEX_MS;
    e.send(Event::Tick);
    let a = &e.state.agents[R1];
    assert!(a.retiring.is_none() && a.owed.is_none() && a.paused);
}

#[test]
fn a_new_round_starts_a_foreman_stopped_between_turns() {
    let mut e = Engine::local();
    e.verify(CARD, HEAD, BASE);
    e.review(CARD, HEAD, Some(ISSUE));
    let foreman = format!("{}/foreman", crate::reviews::gate::id_of(&e.state.cards[CARD]));
    e.operator(Command::Stop { card: None, agent: Some(AgentKey::new(foreman.clone())) });
    assert_eq!(e.state.agents[foreman.as_str()].status, AgentStatus::Idle);
    assert!(e.state.agents[foreman.as_str()].paused);
    e.import(BASE);
    e.verify(CARD, "second", BASE);
    assert!(!e.state.agents[foreman.as_str()].paused);
    e.review(CARD, "second", None);
}

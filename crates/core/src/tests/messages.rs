use super::*;
use crate::decide::Intent;
use mork_types::command::Delivery;
use mork_types::job::Live;
use mork_types::state::Settlement;

fn start_with_live(e: &mut Engine, key: &str, live: Live) -> JobId {
    let id = e.start_turn(key);
    let mut job = e.state.jobs[&id].clone();
    job.spec.live = Some(live);
    e.state.commit(&[Change::PutJob(Box::new(job))]);
    id
}

fn two_researchers() -> Engine {
    let mut e = Engine::seat_engine();
    put_agent(&mut e, R2, Role::Researcher, "app-1/researcher-2/dm", Some(BUILDER));
    let mut r2 = e.state.agents[R2].clone();
    r2.choice = e.state.agents[R1].choice.clone();
    e.state.commit(&[Change::PutAgent(r2)]);
    e.container(CARD, "researcher-2", Some(BASE));
    e.say("researcher-1", "ONE");
    e.say("researcher-2", "TWO");
    e
}

#[test]
fn messages_before_a_turn_batch_and_late_messages_depend_on_live_delivery() {
    let mut e = Engine::seat_engine();
    let (agy_model, agy_effort) = catalog_pair(Cli::Agy, 0);
    let mut r1 = e.state.agents[R1].clone();
    r1.choice =
        Some(Choice { cli: Cli::Agy, account: None, model: agy_model, effort: agy_effort, by: "operator".into() });
    e.state.commit(&[Change::PutAgent(r1)]);
    e.say("researcher-1", "M-ONE");
    e.say("researcher-1", "M-TWO");
    assert_eq!(e.due(), vec![R1]);
    assert_eq!(e.token_count(R1, "M-ONE"), 1);
    assert_eq!(e.token_count(R1, "M-TWO"), 1);

    let id = start_with_live(&mut e, R1, Live::Agy);
    let d = e.say("researcher-1", "M-THREE");
    assert!(!d.intents.iter().any(|i| matches!(i, Intent::Deliver { .. })));
    assert!(e.due().is_empty());
    e.end_reply(id, "reported", false, vec![]);
    assert_eq!(e.due(), vec![R1]);
    assert_eq!(e.token_count(R1, "M-THREE"), 1);
    assert_eq!(e.token_count(R1, "M-ONE"), 0);
    assert_eq!(e.token_count(R1, "M-TWO"), 0);

    e.config
        .pools
        .insert("alpha".into(), PoolConfig { cli: Some(Cli::Claude), monthly: Some(1), ..Default::default() });
    e.accounts.insert(
        "alpha".into(),
        ClaudeAccountStatus { auth: mork_types::usage::ClaudeAuth::Ready, stamp: Some("s1".into()) },
    );
    let (claude_model, claude_effort) = catalog_pair(Cli::Claude, 0);
    let mut r1 = e.state.agents[R1].clone();
    r1.choice = Some(Choice {
        cli: Cli::Claude,
        account: Some("alpha".into()),
        model: claude_model,
        effort: claude_effort,
        by: "operator".into(),
    });
    e.state.commit(&[Change::PutAgent(r1)]);
    let id = start_with_live(&mut e, R1, Live::Claude { session: "s".into() });
    let d = e.say("researcher-1", "M-FOUR");
    let seq = d.answer.unwrap().unwrap()["say"]["seq"].as_u64().unwrap();
    assert_eq!(
        d.intents
            .iter()
            .filter(|i| matches!(i, Intent::Deliver { seq: s, job, .. } if *s == seq && *job == id))
            .count(),
        1
    );

    let mut unread = clone_engine(&e);
    e.end_reply(id.clone(), "reported", false, vec![seq]);
    assert!(e.state.agents[R1].owed.is_none() && !e.due().contains(&R1.to_owned()));
    e.say("researcher-1", "M-FIVE");
    assert!(e.due().contains(&R1.to_owned()));
    assert_eq!(e.token_count(R1, "M-FIVE"), 1);
    assert_eq!(e.token_count(R1, "M-FOUR"), 0);

    unread.end_reply(id, "reported", false, vec![]);
    assert_eq!(unread.state.agents[R1].missed, vec![seq]);
    assert!(unread.due().contains(&R1.to_owned()));
    assert_eq!(unread.token_count(R1, "M-FOUR"), 1);
    assert_eq!(unread.token_count(R1, "M-THREE"), 0);
    let next = unread.start_turn(R1);
    unread.end_reply(next, "reported", false, vec![]);
    assert!(unread.state.agents[R1].owed.is_none() && !unread.due().contains(&R1.to_owned()));
}

#[test]
fn send_now_drops_the_interrupted_reply_and_keeps_other_agents_running() {
    let mut e = Engine::seat_engine();
    e.say("researcher-1", "M-ONE");
    e.say("builder", "B-ONE");
    let b_job = e.start_turn(BUILDER);
    let r_job = start_with_live(&mut e, R1, Live::Claude { session: "s".into() });

    let d = e.send(Event::Command {
        from: Sender::Operator,
        cmd: Command::Say {
            place: CARD.into(),
            to: Some("researcher-1".into()),
            text: "M-NOW".into(),
            images: None,
            kind: None,
            delivery: Some(Delivery::Now),
            ask: None,
            choice: None,
        },
    });
    let stops: Vec<_> = d
        .intents
        .iter()
        .filter_map(|i| match i {
            Intent::StopJob { id } => Some(id),
            _ => None,
        })
        .collect();
    assert_eq!(stops, vec![&r_job]);
    assert!(!e.state.jobs[&b_job].stop_requested);
    assert!(e.due().is_empty());

    e.end_reply(r_job.clone(), "blocked", true, vec![]);
    assert_eq!(e.state.jobs[&r_job].settled, Some(Settlement::Stopped));
    assert!(!e.state.asks.values().any(|a| a.open && a.kind == AskKind::Blocked));
    assert!(!e.state.messages.iter().any(|m| m.hand.is_some()));
    assert_eq!(e.due(), vec![R1]);
    assert_eq!(e.token_count(R1, "M-ONE"), 1);
    assert_eq!(e.token_count(R1, "M-NOW"), 1);
    assert!(!e.state.jobs[&b_job].stop_requested);

    let next = e.start_turn(R1);
    e.end_reply(next, "reported", false, vec![]);
    assert!(e.due().is_empty());
    e.end_reply(b_job.clone(), "working", false, vec![]);
    assert_eq!(e.state.jobs[&b_job].settled, Some(Settlement::Applied));
}

#[test]
fn parent_wakes_once_when_last_child_ends_and_immediately_on_child_ask() {
    for how in 0..4 {
        let mut e = two_researchers();
        let a = e.start_turn(R1);
        let b = e.start_turn(R2);
        e.end_reply(a, "reported", false, vec![]);
        assert!(!e.due().contains(&BUILDER.to_owned()), "how={how}");
        match how {
            0 => e.end_reply(b, "reported", false, vec![]),
            1 => {
                e.operator(Command::Stop { card: None, agent: Some(R2.into()) });
                assert!(!e.due().contains(&BUILDER.to_owned()));
                e.send(Event::JobEnded { id: b, end: JobEnd::Stopped });
            }
            2 => {
                e.send(Event::JobEnded { id: b, end: JobEnd::Failed { words: "boom".into() } });
            }
            _ => {
                e.send(Event::JobEnded { id: b, end: JobEnd::Cut { session: Default::default(), lost: None } });
            }
        }
        assert!(e.due().contains(&BUILDER.to_owned()), "how={how}");
        let bt = e.start_turn(BUILDER);
        e.send(Event::Tick);
        e.end_reply(bt, "working", false, vec![]);
        assert!(e.state.agents[BUILDER].owed.is_none(), "how={how}");
        assert!(!e.state.agents[BUILDER].wake_after, "how={how}");
        assert!(e.state.agents[BUILDER].held_reports.is_none(), "how={how}");
        e.answer(CARD, json!({"branch": CARD, "head": HEAD, "clean": true, "dirty": [], "bundle": true}));
        let take = e.start_action(|w| matches!(w, ActionWhat::Take { head, .. } if head == HEAD));
        e.done(
            take,
            json!({"head": HEAD, "fork": BASE, "base_tip": BASE, "changed": ["lib.rs"], "lines": 1, "rewrites_pushed": false, "contents": {"lib.rs": HEAD}}),
        );
        assert!(e.due().is_empty(), "how={how}");
    }

    let mut e = two_researchers();
    let a = e.start_turn(R1);
    e.start_turn(R2);
    e.end_reply(a, "blocked", true, vec![]);
    assert!(e.due().contains(&BUILDER.to_owned()));
    assert!(e.records("reply.refused").next().is_none());
}

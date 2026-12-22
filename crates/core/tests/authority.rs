// fac-702, fac-668: authority checks on held landing actions, builder picks and orchestrators' messages to each other.
// why: test code: a failed unwrap is the test failing, which 1.12.4 leaves to tests.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::{Sim, sha};
use mork_core::decide::{Decision, Event};
use mork_core::messages::wakes;
use mork_core::state::Change;
use mork_types::action::{Action, ActionStatus, ActionWhat};
use mork_types::card::{Landing, Stage};
use mork_types::orchestrator::{OrchestratorEvent, OrchestratorWhat};
use mork_types::protocol::ErrorCode;
use mork_types::state::Sender;
use mork_types::work::ActionFailure;
use mork_types::{ActionId, CardId, Command};
use serde_json::{Value, json};

fn put_held_action(sim: &mut Sim, id: &str, what: ActionWhat) -> ActionId {
    let aid = ActionId::new(id);
    sim.state.actions.insert(
        aid.clone(),
        Action {
            id: aid.clone(),
            key: format!("k:{id}"),
            what,
            status: ActionStatus::Held,
            created_ms: sim.now,
            done_ms: None,
            attempts: 1,
            words: Some("held for test".into()),
            result: None,
            cancelled: false,
            withdrawn: false,
            unwritten: None,
            door: None,
        },
    );
    aid
}

#[test]
fn a_seat_refused_brief_is_directed_to_the_builder_and_its_orchestrator() {
    let mut sim = Sim::new();
    sim.through_brief("web-1", "web");
    let err = sim.cmd(Sender::Agent("web-1/researcher-1".into()), json!({"brief": {"card": "web-1"}})).unwrap_err();
    assert_eq!(err.code, ErrorCode::Buzz);
    assert!(err.message.contains("suggests it to web-1's builder"), "{}", err.message);
    assert!(err.message.contains("open question with the project's orchestrator"), "{}", err.message);
}

fn prepare_merging_card(sim: &mut Sim, card: &str, project: &str) {
    sim.through_brief(card, project);
    let mut c = sim.card(card);
    c.stage = Stage::Merging;
    c.head = Some(sha("h1"));
    c.landing = Some(Landing::Merge { tree: Some(sha("t1").to_string()), base: sha("b1"), commit: Some(sha("c1")) });
    sim.state.cards.insert(CardId::new(card), c);
}

fn put_held_merge(sim: &mut Sim, id: &str, card: &str, pr: u64) -> ActionId {
    put_held_action(
        sim,
        id,
        ActionWhat::Merge {
            card: CardId::new(card),
            pr,
            head: sha("h1"),
            tree: Some(sha("t1").to_string()),
            base: sha("b1"),
            repo: "/r/ex".into(),
            dest: None,
        },
    )
}

#[test]
fn non_operators_are_buzzed_on_held_merge_and_move_base_done_or_dropped() {
    let mut sim = Sim::new();
    prepare_merging_card(&mut sim, "web-1", "web");
    prepare_merging_card(&mut sim, "ex-1", "ex");

    let move_id = put_held_action(
        &mut sim,
        "act-move",
        ActionWhat::MoveBase {
            card: CardId::new("web-1"),
            project: "web".into(),
            base: "master".into(),
            from: sha("b1"),
            target: sha("c1"),
        },
    );
    let merge_id = put_held_merge(&mut sim, "act-merge", "ex-1", 7);
    let orphan_merge_id = put_held_merge(&mut sim, "act-orphan", "ex-999", 99);

    let take = put_held_action(
        &mut sim,
        "act-take",
        ActionWhat::Take { card: "web-1".into(), head: sha("c1"), job: "j".into() },
    );
    let unauthorized = [
        Sender::Agent("web-1/builder".into()),
        Sender::Agent("ex-1/builder".into()),
        Sender::Orchestrator("web".into()),
        Sender::Orchestrator("ex".into()),
        Sender::Orchestrator("mork".into()),
    ];

    for aid in [&move_id, &merge_id, &orphan_merge_id, &take] {
        for sender in &unauthorized {
            for cmd in [
                json!({"action.done": {"action": aid.as_str(), "note": "done"}}),
                json!({"action.drop": {"action": aid.as_str()}}),
                json!({"action.retry": {"action": aid.as_str()}}),
            ] {
                let err = sim.cmd(sender.clone(), cmd.clone()).unwrap_err();
                assert_eq!(err.code, ErrorCode::Buzz, "{sender:?} {cmd} must be buzzed");
            }
        }
        assert_eq!(sim.state.actions[aid].status, ActionStatus::Held);
    }

    assert_eq!(sim.stage("web-1"), Stage::Merging);
    assert_eq!(sim.stage("ex-1"), Stage::Merging);
    assert!(!sim.has_action(|w| matches!(w, ActionWhat::RemoveClone { .. })));

    // Operator retains full authority over held landing actions.
    sim.operator(json!({"action.drop": {"action": merge_id.as_str()}})).unwrap();
    assert_eq!(sim.state.actions[&merge_id].status, ActionStatus::Dropped);
    sim.operator(json!({"action.done": {"action": move_id.as_str(), "note": "moved by hand"}})).unwrap();
    assert_eq!(sim.state.actions[&move_id].status, ActionStatus::Done);
    assert_eq!(sim.stage("web-1"), Stage::Done);
}

#[test]
fn held_action_failure_from_landing_stays_operator_only() {
    let mut sim = Sim::new();
    prepare_merging_card(&mut sim, "web-1", "web");
    let move_id = put_held_action(
        &mut sim,
        "act-live",
        ActionWhat::MoveBase {
            card: CardId::new("web-1"),
            project: "web".into(),
            base: "master".into(),
            from: sha("b1"),
            target: sha("c1"),
        },
    );
    // Simulate a held action returned from a failure (Pending -> Started -> Held).
    sim.state.actions.get_mut(&move_id).unwrap().status = ActionStatus::Pending;
    sim.returned(&move_id, Err(ActionFailure::Failed { words: "hook refused".into() }));
    assert_eq!(sim.state.actions[&move_id].status, ActionStatus::Held);

    let err = sim
        .cmd(
            Sender::Agent("web-1/builder".into()),
            json!({"action.done": {"action": move_id.as_str(), "note": "bypass"}}),
        )
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::Buzz);
    assert_eq!(sim.stage("web-1"), Stage::Merging);
    assert_eq!(sim.state.actions[&move_id].status, ActionStatus::Held);
}

fn said(sim: &mut Sim, from: &Sender, say: Value) -> Decision {
    let cmd = Command::parse(&json!({ "say": say }), false).unwrap();
    sim.apply(Event::Command { from: from.clone(), cmd })
}

fn stream(d: &Decision) -> Vec<&OrchestratorEvent> {
    d.changes.iter().filter_map(|c| if let Change::AddOrchestratorEvent(e) = c { Some(e) } else { None }).collect()
}

fn refused(sim: &mut Sim, from: &Sender, say: Value) {
    let d = said(sim, from, say.clone());
    assert_eq!(d.answer.unwrap().unwrap_err().code, ErrorCode::Refused, "{from:?} {say}");
    assert!(d.changes.is_empty(), "{from:?} {say} posts nothing");
}

// Each stream line a decision adds: its project, whether it is a request, and the wake line it gives.
fn woken(d: &Decision) -> Vec<(String, bool, Option<String>)> {
    let request = |w: &OrchestratorWhat| matches!(w, OrchestratorWhat::Message { request: true, .. });
    stream(d).iter().map(|e| (e.project.to_string(), request(&e.what), wakes::line(&e.what))).collect()
}

#[test]
fn an_orchestrator_messages_another_or_every_other_in_main_and_nobody_else_does() {
    let mut sim = Sim::new();
    sim.through_brief("web-1", "web");
    let os = sim.config.projects["ex"].clone();
    sim.config.projects.insert("os".into(), os);
    let web = Sender::Orchestrator("web".into());
    let request = |p: &str| (p.to_owned(), true, Some("request from orchestrator:web in main".to_owned()));
    let message = |p: &str| (p.to_owned(), false, Some("message from orchestrator:web in main".to_owned()));

    // A request to one: posted once in main, on that orchestrator's stream alone, flagged, its wake line who and where.
    let before = sim.messages("main").len();
    let to_ex = json!({"place": "main", "to": "orchestrator:ex", "text": "Pause ex-1?", "kind": "request"});
    let d = said(&mut sim, &web, to_ex);
    let seq = sim.messages("main").last().unwrap().seq;
    assert_eq!(d.answer, Some(Ok(json!({"say": {"seq": seq, "to": "orchestrator:ex"}}))));
    assert_eq!(sim.messages("main").len(), before + 1);
    assert!(!d.changes.iter().any(|c| matches!(c, Change::PutAgent(_))), "it wakes no seat");
    assert_eq!(woken(&d), [request("ex")]);
    let what = OrchestratorWhat::Message {
        place: "main".into(),
        card: None,
        from: "orchestrator:web".into(),
        text: "Pause ex-1?".into(),
        request: true,
    };
    assert_eq!(stream(&d)[0].what, what);

    // To every other one, by a leading `@name` or `to`: an update or a message with no kind wakes each as a message,
    // a request as a request.
    let d = said(&mut sim, &web, json!({"place": "main", "text": "@orchestrators Mork reloaded.", "kind": "update"}));
    let seq = sim.messages("main").last().unwrap().seq;
    assert_eq!(d.answer, Some(Ok(json!({"say": {"seq": seq, "to": "orchestrators"}}))));
    assert_eq!(woken(&d), [message("ex"), message("os")]);
    let d = said(&mut sim, &web, json!({"place": "main", "to": "orchestrators", "text": "Reloaded again."}));
    assert_eq!(woken(&d), [message("ex"), message("os")]);
    let all = json!({"place": "main", "to": "orchestrators", "text": "Who runs ex-1?", "kind": "request"});
    let d = said(&mut sim, &web, all);
    assert_eq!(woken(&d), [request("ex"), request("os")]);
    let response =
        json!({"place": "main", "to": "orchestrator:ex", "text": "The review is complete.", "kind": "response"});
    let d = said(&mut sim, &web, response);
    assert_eq!(woken(&d), [message("ex")]);
    assert_eq!(sim.messages("main").last().unwrap().intent, Some(mork_types::reply::Intent::Response));

    // Refused, nothing posted: itself, an unknown project, a bare `orchestrator`, a choice, a delivery, a place but main,
    // and the operator's or a seat's message to either name.
    let seat = Sender::Agent("web-1/builder".into());
    let cases = [
        (&web, json!({"place": "main", "to": "orchestrator:web", "text": "Me"})),
        (&web, json!({"place": "main", "to": "orchestrator:nope", "text": "Who"})),
        (&web, json!({"place": "main", "to": "orchestrator", "text": "Which"})),
        (&web, json!({"place": "main", "to": "orchestrator:ex", "text": "Pick", "choice": 1})),
        (&web, json!({"place": "main", "to": "orchestrator:ex", "text": "Now", "delivery": "now"})),
        (&web, json!({"place": "main", "to": "orchestrator:ex", "text": "Queue", "delivery": "queued"})),
        (&web, json!({"place": "web-1", "to": "orchestrator:ex", "text": "Here"})),
        (&Sender::Operator, json!({"place": "main", "to": "orchestrator:ex", "text": "Mine"})),
        (&Sender::Operator, json!({"place": "main", "to": "orchestrators", "text": "All mine"})),
        (&seat, json!({"place": "main", "to": "orchestrator:ex", "text": "Seat", "kind": "request"})),
        (&seat, json!({"place": "main", "to": "orchestrators", "text": "Seats", "kind": "request"})),
    ];
    for (from, say) in cases {
        refused(&mut sim, from, say);
    }

    // With no other project configured, `orchestrators` would reach nobody.
    sim.config.projects.retain(|p, _| p.as_str() == "web");
    refused(&mut sim, &web, json!({"place": "main", "to": "orchestrators", "text": "Anyone?"}));
}

fn put_agent(sim: &mut Sim, key: &str, seat: &str, role: mork_types::reply::Role, place: &str) {
    let who = mork_core::messages::places::Who { key: key.into(), seat: seat.into(), role, place: place.into() };
    let mut a = mork_core::post::new_agent(&who);
    a.choice = Some(mork_types::state::Choice {
        cli: mork_types::config::Cli::Codex,
        account: None,
        model: "gpt-6.2-sol".into(),
        effort: mork_types::config::Effort::Xhigh,
        by: mork_core::agents::choice::ENGINE.into(),
    });
    sim.state.agents.insert(who.key, a);
}

#[test]
fn project_orchestrator_picks_own_seats_and_preserves_attribution() {
    use mork_core::decide::{JobEnd, SessionSeen};
    use mork_types::config::{Cli, Effort};
    use mork_types::reply::Role;

    let mut sim = Sim::new();
    let ex = Sender::Orchestrator("ex".into());
    sim.through_brief("ex-1", "ex");
    sim.cmd(
        Sender::Agent("ex-1/builder".into()),
        json!({
            "spawn": {"card": "ex-1", "role": "researcher", "task": "Check", "difficulty": "code=2.0"}
        }),
    )
    .unwrap();
    sim.operator(json!({"review.branch": {"project": "ex", "branch": "feat", "difficulty": "2.5"}})).unwrap();
    let rc = "branch-ex-feat";
    sim.cmd(Sender::Agent(format!("{rc}/foreman").into()), json!({
        "spawn": {"card": rc, "role": "reviewer", "task": "Review", "topic": "correctness", "difficulty": "correctness=2.5"}
    }))
    .unwrap();
    let mut lookback = sim.card("ex-1");
    lookback.id = CardId::new("lookback-ex-1");
    lookback.mode = mork_types::card::Mode::Report;
    lookback.stage = Stage::Report;
    sim.state.cards.insert(lookback.id.clone(), lookback);
    put_agent(&mut sim, "lookback-ex-1/foreman", "foreman", Role::Foreman, "lookback-ex-1");

    // JSON parse and owning orchestrator pick on builder auto-resolves the sole Claude pool without returning `by`.
    let pick_json = json!({"pick": {"agent": "ex-1/builder", "model": "claude-fable-5-2", "effort": "max"}});
    assert!(matches!(Command::parse(&pick_json, false).unwrap(), Command::Pick { .. }));
    let res = sim.cmd(ex.clone(), pick_json).unwrap();
    assert!(res["pick"].get("by").is_none());
    assert_eq!(res["pick"]["account"], "live");
    assert_eq!(res["pick"]["pending"], true);
    assert_eq!(res["pick"]["fresh"], true);
    let pick_row = sim.journal.iter().rev().find(|(_, k, _, _)| k == "pick").unwrap();
    assert_eq!(pick_row.3["by"], "orchestrator:ex");

    // Opening the DM inherits the builder's orchestrator pick.
    sim.operator(json!({"dm": {"card": "ex-1", "role": "builder"}})).unwrap();
    let dm = &sim.state.agents["ex-1/builder/dm"];
    assert_eq!(
        dm.choice.as_ref().map(|c| (c.by.as_str(), c.model.as_str())),
        Some(("orchestrator:ex", "claude-fable-5-2"))
    );

    // Launching a started session records `by` on choice, Fresh, pick.switch and cost through State round-trip.
    let b = sim.state.agents.get_mut("ex-1/builder").unwrap();
    b.session = Some(mork_types::SessionId::new("s-old"));
    b.session_started = true;
    b.owed = Some(mork_types::state::Owed::Wake);
    let round_tripped: mork_types::state::Agent =
        serde_json::from_value(serde_json::to_value(&sim.state.agents["ex-1/builder"]).unwrap()).unwrap();
    assert_eq!(round_tripped.pending.as_ref().unwrap().by, "orchestrator:ex");
    let job_id = sim.turn_started("ex-1/builder");
    let b = &sim.state.agents["ex-1/builder"];
    assert_eq!(b.choice.as_ref().unwrap().by, "orchestrator:ex");
    assert_eq!(b.fresh.as_ref().unwrap().by, "orchestrator:ex");
    let launched: mork_types::state::Agent = serde_json::from_value(serde_json::to_value(b).unwrap()).unwrap();
    assert_eq!(launched.choice.as_ref().unwrap().by, "orchestrator:ex");
    assert_eq!(launched.fresh.as_ref().unwrap().by, "orchestrator:ex");
    let sw = sim.journal.iter().rev().find(|(_, k, _, _)| k == "pick.switch").unwrap();
    assert_eq!((sw.3["by"].as_str(), sw.3["account"].as_str()), (Some("orchestrator:ex"), Some("live")));
    assert_eq!(sim.state.jobs[&job_id].chosen_by.as_deref(), Some("orchestrator:ex"));
    let selection =
        Some(mork_types::cost::Selection { cli: Cli::Claude, model: "claude-fable-5-2".into(), effort: Effort::Max });
    let session = SessionSeen { started: true, answered: true, selection, ..Default::default() };
    sim.apply(Event::JobEnded { id: job_id, end: JobEnd::Finished { reply: Err("done".into()), session } });
    let cost = sim.journal.iter().rev().find(|(_, k, _, _)| k == "cost").unwrap();
    assert_eq!(
        (cost.3["by"].as_str(), cost.3["model"].as_str(), cost.3["effort"].as_str()),
        (Some("orchestrator:ex"), Some("claude-fable-5-2"), Some("max"))
    );
    let reloaded: mork_types::state::Agent =
        serde_json::from_value(serde_json::to_value(&sim.state.agents["ex-1/builder"]).unwrap()).unwrap();
    assert_eq!(reloaded.choice.as_ref().unwrap().by, "orchestrator:ex");

    // Latest manual pick wins in both directions, including same-pair relabeling that drops pending.
    let op_pick = json!({"pick": {"agent": "ex-1/builder", "model": "claude-opus-5-5", "effort": "high"}});
    sim.operator(op_pick).unwrap();
    assert_eq!(sim.state.agents["ex-1/builder"].pending.as_ref().unwrap().by, "operator");
    let same = json!({"pick": {"agent": "ex-1/builder", "model": "claude-fable-5-2", "effort": "max"}});
    sim.cmd(ex.clone(), same.clone()).unwrap();
    let b = &sim.state.agents["ex-1/builder"];
    assert!(b.pending.is_none());
    assert_eq!(b.choice.as_ref().unwrap().by, "orchestrator:ex");
    sim.operator(same).unwrap();
    assert_eq!(sim.state.agents["ex-1/builder"].choice.as_ref().unwrap().by, "operator");
    sim.cmd(ex.clone(), json!({"pick": {"agent": "ex-1/builder", "model": "claude-opus-5-5", "effort": "high"}}))
        .unwrap();
    assert_eq!(sim.state.agents["ex-1/builder"].pending.as_ref().unwrap().by, "orchestrator:ex");
    sim.operator(json!({"pick": {"agent": "ex-1/builder", "model": "claude-fable-5-2", "effort": "low"}})).unwrap();
    assert_eq!(sim.state.agents["ex-1/builder"].pending.as_ref().unwrap().by, "operator");

    // DM, child, review foreman, reviewer and look-back seats all accept the owning orchestrator.
    for key in [
        "ex-1/builder/dm",
        "ex-1/researcher-1",
        "branch-ex-feat/foreman",
        "branch-ex-feat/reviewer-1",
        "lookback-ex-1/foreman",
    ] {
        let cmd = json!({"pick": {"agent": key, "model": "claude-opus-5-5", "effort": "high"}});
        sim.cmd(ex.clone(), cmd).unwrap();
        let a = &sim.state.agents[key];
        assert_eq!(
            a.pending.as_ref().map(|c| (c.cli, c.effort, c.by.as_str())),
            Some((Cli::Claude, Effort::High, "orchestrator:ex")),
            "{key}"
        );
    }
}

#[test]
fn project_orchestrator_pick_refusals_leave_target_unchanged() {
    use mork_types::reply::Role;

    let mut sim = Sim::new();
    let mork_proj = sim.config.projects["ex"].clone();
    sim.config.projects.insert("mork".into(), mork_proj);
    sim.through_brief("web-1", "web");
    sim.through_brief("ex-1", "ex");
    // Card id starts with `ex-`, but its actual owning project is `web`.
    let mut spoof = sim.card("web-1");
    spoof.id = CardId::new("ex-999");
    spoof.project = "web".into();
    sim.state.cards.insert(spoof.id.clone(), spoof);
    put_agent(&mut sim, "ex-999/builder", "builder", Role::Builder, "ex-999");
    put_agent(&mut sim, "main/echo", "echo", Role::Echo, "main");
    put_agent(&mut sim, "orphan/seat", "builder", Role::Builder, "orphan");

    let ex = Sender::Orchestrator("ex".into());
    let mork = Sender::Orchestrator("mork".into());
    let cases = [
        (
            ex.clone(),
            json!({"pick": {"agent": "web-1/builder", "model": "claude-fable-5-2", "effort": "max"}}),
            "web-1/builder",
        ),
        (
            ex.clone(),
            json!({"pick": {"agent": "ex-999/builder", "model": "claude-fable-5-2", "effort": "max"}}),
            "ex-999/builder",
        ),
        (
            ex.clone(),
            json!({"pick": {"agent": "main/echo", "model": "claude-opus-5-5", "effort": "high"}}),
            "main/echo",
        ),
        (ex.clone(), json!({"pick": {"agent": "echo", "model": "claude-opus-5-5", "effort": "high"}}), "main/echo"),
        (
            ex.clone(),
            json!({"pick": {"agent": "orphan/seat", "model": "claude-fable-5-2", "effort": "max"}}),
            "orphan/seat",
        ),
        (
            ex.clone(),
            json!({"pick": {"agent": "ex-404/builder", "model": "claude-fable-5-2", "effort": "max"}}),
            "ex-404/builder",
        ),
        (ex.clone(), json!({"pick": {"agent": "", "model": "claude-fable-5-2", "effort": "max"}}), "ex-1/builder"),
        (ex.clone(), json!({"pick": {"agent": "   ", "model": "claude-fable-5-2", "effort": "max"}}), "ex-1/builder"),
        (
            mork.clone(),
            json!({"pick": {"agent": "web-1/builder", "model": "claude-fable-5-2", "effort": "max"}}),
            "web-1/builder",
        ),
        (
            mork.clone(),
            json!({"pick": {"agent": "ex-999/builder", "model": "claude-fable-5-2", "effort": "max"}}),
            "ex-999/builder",
        ),
        (
            mork.clone(),
            json!({"pick": {"agent": "main/echo", "model": "claude-opus-5-5", "effort": "high"}}),
            "main/echo",
        ),
        (mork.clone(), json!({"pick": {"agent": "echo", "model": "claude-opus-5-5", "effort": "high"}}), "main/echo"),
        (
            mork.clone(),
            json!({"pick": {"agent": "orphan/seat", "model": "claude-fable-5-2", "effort": "max"}}),
            "orphan/seat",
        ),
        (
            mork,
            json!({"pick": {"agent": "mork-404/builder", "model": "claude-fable-5-2", "effort": "max"}}),
            "mork-404/builder",
        ),
        (
            ex.clone(),
            json!({"pick": {"agent": "ex-1/builder", "model": "claude-fable-5-2", "effort": "max", "account": "live"}}),
            "ex-1/builder",
        ),
        (
            ex.clone(),
            json!({"pick": {"agent": "ex-1/builder", "cli": "codex", "model": "gpt-6.2-sol", "effort": "xhigh", "account": "live"}}),
            "ex-1/builder",
        ),
        (ex, json!({"pick": {"agent": "ex-1/builder", "account": ""}}), "ex-1/builder"),
        (
            Sender::Agent("ex-1/builder".into()),
            json!({"pick": {"agent": "ex-1/builder", "model": "claude-fable-5-2", "effort": "max"}}),
            "ex-1/builder",
        ),
        (
            Sender::Agent("web-1/builder".into()),
            json!({"pick": {"agent": "ex-1/builder", "model": "claude-fable-5-2", "effort": "max"}}),
            "ex-1/builder",
        ),
        (
            Sender::Agent("ex-1/researcher-1".into()),
            json!({"pick": {"agent": "ex-1/builder", "model": "claude-fable-5-2", "effort": "max"}}),
            "ex-1/builder",
        ),
        (
            Sender::Pa,
            json!({"pick": {"agent": "ex-1/builder", "model": "claude-fable-5-2", "effort": "max"}}),
            "ex-1/builder",
        ),
        (
            Sender::Engine,
            json!({"pick": {"agent": "ex-1/builder", "model": "claude-fable-5-2", "effort": "max"}}),
            "ex-1/builder",
        ),
    ];
    for (from, cmd, target) in cases {
        let before_agent = sim.state.agents.get(target).cloned();
        let before_len = sim.journal.len();
        let err = sim.cmd(from.clone(), cmd.clone()).unwrap_err();
        assert_eq!(err.code, ErrorCode::Buzz, "{from:?} {cmd}");
        assert_eq!(sim.state.agents.get(target), before_agent.as_ref(), "{from:?} {cmd}");
        assert!(sim.journal.len() > before_len, "{from:?} {cmd}");
        let last = sim.journal.last().unwrap();
        assert_eq!((last.1.as_str(), last.3["command"].as_str()), ("buzz", Some("pick")), "{from:?} {cmd}");
    }

    // Operator authority is unchanged on main and spoofed cards.
    sim.operator(json!({"pick": {"agent": "ex-999/builder", "model": "claude-fable-5-2", "effort": "max"}})).unwrap();
    assert_eq!(sim.state.agents["ex-999/builder"].pending.as_ref().unwrap().by, "operator");
    sim.operator(json!({"pick": {"agent": "echo", "model": "claude-opus-5-5", "effort": "high"}})).unwrap();
    assert_eq!(sim.state.agents["main/echo"].pending.as_ref().unwrap().by, "operator");
}

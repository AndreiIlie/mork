// fac-702: authority checks on held landing actions and builder picks.
// why: test code: a failed unwrap is the test failing, which 1.12.4 leaves to tests.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::{Sim, sha};
use mork_types::action::{Action, ActionStatus, ActionWhat};
use mork_types::card::{Landing, Stage};
use mork_types::protocol::ErrorCode;
use mork_types::state::Sender;
use mork_types::work::ActionFailure;
use mork_types::{ActionId, CardId};
use serde_json::json;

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

    let unauthorized = [
        Sender::Agent("web-1/foreman".into()),
        Sender::Agent("ex-1/foreman".into()),
        Sender::Orchestrator("web".into()),
        Sender::Orchestrator("ex".into()),
        Sender::Orchestrator("mork".into()),
    ];

    for aid in [&move_id, &merge_id, &orphan_merge_id] {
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
            Sender::Agent("web-1/foreman".into()),
            json!({"action.done": {"action": move_id.as_str(), "note": "bypass"}}),
        )
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::Buzz);
    assert_eq!(sim.stage("web-1"), Stage::Merging);
    assert_eq!(sim.state.actions[&move_id].status, ActionStatus::Held);
}

#[test]
fn a_builders_foreman_operator_and_orchestrators_can_pick_it() {
    let mut sim = Sim::new();
    sim.through_brief("web-1", "web");
    sim.through_brief("web-2", "web");

    sim.config.picks = serde_json::from_value(json!({
        "researcher": [{"cli": "claude", "model": "claude-opus-5-5", "label": "opus 5.5", "efforts": ["high"]}]
    }))
    .unwrap();
    // Spawn a researcher on web-1 so we cover child seats too.
    sim.cmd(
        Sender::Agent("web-1/foreman".into()),
        json!({
            "spawn": {
                "card": "web-1",
                "role": "researcher",
                "model": "claude-opus-5-5",
                "effort": "high",
                "task": "Check helper"
            }
        }),
    )
    .unwrap();

    let pick_builder = json!({"pick": {"agent": "web-1/builder-1", "model": "claude-opus-5-5", "effort": "high"}});

    sim.cmd(Sender::Agent("web-1/foreman".into()), pick_builder.clone()).unwrap();
    assert_eq!(sim.state.agents["web-1/builder-1"].pending.as_ref().unwrap().by, "web-1/foreman");
    for seat in ["web-1/builder-1", "web-1/researcher-1", "web-2/foreman", "web-2/builder-1"] {
        let err = sim.cmd(Sender::Agent(seat.into()), pick_builder.clone()).unwrap_err();
        assert_eq!(err.code, ErrorCode::Refused, "{seat} must be refused picking web-1/builder-1");
    }

    // Same-project orchestrator, another project's orchestrator, and operator are allowed.
    let pick_sonnet = json!({"pick": {"agent": "web-1/builder-1", "model": "claude-sonnet-5-5", "effort": "high"}});
    sim.cmd(Sender::Orchestrator("web".into()), pick_sonnet).unwrap();
    assert_eq!(sim.state.agents["web-1/builder-1"].pending.as_ref().unwrap().model, "claude-sonnet-5-5");

    let pick_xhigh = json!({"pick": {"agent": "web-1/builder-1", "model": "claude-sonnet-5-5", "effort": "xhigh"}});
    sim.cmd(Sender::Orchestrator("ex".into()), pick_xhigh).unwrap();
    assert_eq!(sim.state.agents["web-1/builder-1"].pending.as_ref().unwrap().by, "orchestrator:ex");

    let pick_operator = json!({"pick": {"agent": "web-1/builder-1", "model": "claude-opus-5-5", "effort": "high"}});
    sim.cmd(Sender::Operator, pick_operator).unwrap();
    assert_eq!(sim.state.agents["web-1/builder-1"].pending.as_ref().unwrap().by, "operator");
}

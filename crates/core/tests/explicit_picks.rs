// why: a refused setup command or missing review fails the fixture.
#![allow(clippy::unwrap_used)]

mod common;

use common::{Sim, reply, sha};
use mork_core::decide::Event;
use mork_types::config::{Cli, Effort, SOL};
use mork_types::state::{AgentStatus, Owed, Sender};
use mork_types::usage::{Held, Stance};
use mork_types::work::Purpose;
use serde_json::{Value, json};

const CARD: &str = "web-1";
const FOREMAN: &str = "web-1/foreman";
const PASS: &str = "lookback-web-1";
const PASS_FOREMAN: &str = "lookback-web-1/foreman";
const PASS_DM: &str = "lookback-web-1/foreman/dm";

fn pick(agent: &str) -> Value {
    json!({"pick":{"agent":agent,"model":SOL,"effort":"high","cli":"codex"}})
}

fn pool(s: &mut Sim, stance: Stance) {
    s.state.stances.insert("codex".into(), Held { pool: "codex".into(), stance, until_ms: None });
}

#[test]
fn each_manual_start_requires_a_pair() {
    let mut s = Sim::new();
    s.board(CARD, "web");
    let pr = serde_json::from_value(json!({"pr":7,"title":"Change","author":"colleague","branch":"feature",
        "dest":"master","head":sha("head"),"fork":false,"ours":false}))
    .unwrap();
    s.state.world.open_prs.insert("ex".into(), vec![pr]);
    for (name, input) in [
        ("start", json!({"card":CARD})),
        ("lookback", json!({"project":"web"})),
        ("review.branch", json!({"project":"web","branch":"feature"})),
        ("review", json!({"project":"ex","pr":7})),
        ("review.merge", json!({"project":"ex","pr":7})),
    ] {
        for key in ["model", "effort"] {
            let mut partial = input.clone();
            partial[key] = if key == "model" { json!(SOL) } else { json!("high") };
            let refusal = s.operator(json!({(name):partial})).unwrap_err();
            assert!(refusal.message.contains("model and an effort"), "{name}: {refusal:?}");
        }
    }
    assert!(s.state.cards.is_empty());
    assert!(s.state.agents.is_empty());
}

#[test]
fn automatic_report_and_early_dm_wait_owed_until_the_projects_pick() {
    let mut s = Sim::new();
    s.config.projects.get_mut("web").unwrap().passes.insert(
        mork_types::lookback::Read::Pulse,
        serde_json::from_value(json!({"mode":"scheduled","notes":1})).unwrap(),
    );
    s.apply(Event::Tick);
    s.operator(json!({"notes.add":{"project":"web","kind":"lesson","text":"A note"}})).unwrap();
    let start = s.apply(Event::Tick);
    assert!(start.changes.iter().any(|change| matches!(change,
        mork_core::state::Change::AddOrchestratorEvent(e)
            if e.project.as_str() == "web" && matches!(&e.what,
                mork_types::orchestrator::OrchestratorWhat::Message { request: true, card: Some(id), .. }
                    if id.as_str() == PASS)
    )));
    s.settle_actions();
    s.answer_job(
        "pass clone",
        |p| matches!(p, Purpose::Clone { card, .. } if card.as_str() == PASS),
        json!({"lookback":{}}),
    );
    s.operator(json!({"say":{"place":PASS_DM,"text":"A note for the DM."}})).unwrap();
    for key in [PASS_FOREMAN, PASS_DM] {
        let a = &s.state.agents[key];
        assert_eq!(a.owed, Some(Owed::Wake));
        assert_eq!(a.status, AgentStatus::Idle);
        assert!(!s.owed(key));
    }
    let requests = s.engine_to(PASS, "orchestrator:web");
    assert_eq!(requests.iter().filter(|m| m.headline == "Pick the foreman").count(), 1);
    assert!(s.cmd(Sender::Orchestrator("ex".into()), pick(PASS_FOREMAN)).is_err());
    s.cmd(Sender::Orchestrator("web".into()), pick(PASS_FOREMAN)).unwrap();
    for key in [PASS_FOREMAN, PASS_DM] {
        assert!(s.owed(key));
        let a = &s.state.agents[key];
        let choice = a.pending.as_ref().or(a.choice.as_ref()).unwrap();
        assert_eq!((choice.cli, choice.model.as_str(), choice.effort), (Cli::Codex, SOL, Effort::High));
    }
}

#[test]
fn submission_refuses_missing_or_closed_review_pair() {
    let mut s = Sim::new();
    s.through_brief(CARD, "web");
    let mut missing = reply("built", "Ready");
    missing["review"] = Value::Null;
    let refused = s.turn(FOREMAN, missing);
    assert!(
        refused
            .journal
            .iter()
            .any(|j| j.kind == "reply.refused" && j.data["reason"].as_str().unwrap().contains("model and effort"))
    );
    assert!(!s.owed(FOREMAN));
    s.take(CARD, "work", "base1", &["src/a.rs"]);
    pool(&mut s, Stance::Skip);
    let closed = s.turn(FOREMAN, reply("built", "Ready"));
    assert!(
        closed
            .journal
            .iter()
            .any(|j| j.kind == "reply.refused" && j.data["reason"].as_str().unwrap().contains("pool is closed"))
    );
    assert!(!s.card(CARD).gates.built_pending);
}

#[test]
fn head_moving_submission_holds_the_review_for_its_picker_and_operator_can_release_it() {
    let mut s = Sim::new();
    s.through_brief(CARD, "web");
    s.built(CARD, "new-head", "base1");
    assert_eq!(s.card(CARD).head, Some(sha("new-head")));
    assert_eq!(s.card(CARD).review_pick.unwrap().by, FOREMAN);
    let review = s.review_card(CARD);
    let reviewer = format!("{review}/foreman");
    s.checks(CARD, 0, &[]);
    s.candidate(CARD);
    pool(&mut s, Stance::Skip);
    s.answer_job("review clone", |p| matches!(p, Purpose::Clone { card, .. } if card.as_str() == review), json!({}));
    s.apply(Event::Tick);
    assert_eq!(s.state.agents[reviewer.as_str()].owed, Some(Owed::Wake));
    assert!(!s.owed(&reviewer));
    s.apply(Event::Tick);
    let asks = s.engine_to(CARD, "foreman");
    assert_eq!(asks.iter().filter(|m| m.headline == "Pick the review foreman again").count(), 1);
    assert!(s.cmd(Sender::Agent("web-2/foreman".into()), pick(&reviewer)).is_err());
    s.operator(pick(&reviewer)).unwrap();
    assert!(s.owed(&reviewer));
    s.turn_started(&reviewer);
    assert_eq!(s.state.agents[reviewer.as_str()].choice.as_ref().unwrap().by, "operator");
}

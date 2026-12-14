// fac-644: brief-step helpers mutate the caller's card in place instead of reloading through `Poster::card`.

// why: test code: a failed unwrap is the test failing.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::{Sim, reply};
use mork_core::decide::Decision;
use mork_core::lifecycle::brief;
use mork_core::post::Poster;
use mork_types::ask::AskKind;
use mork_types::card::{MockStep, Stage};
use mork_types::state::Sender;
use mork_types::work::Purpose;
use serde_json::{Value, json};

const CARD: &str = "web-1";

fn start_brief(s: &mut Sim, start: Value) {
    s.board(CARD, "web");
    let mut cmd = json!({"card": CARD, "difficulty": "3.5"});
    for (k, v) in start.as_object().unwrap() {
        cmd[k] = v.clone();
    }
    s.operator(json!({"start": cmd})).unwrap();
    s.settle_actions();
    let id = s.open_jobs(|p| matches!(p, Purpose::Clone { card: c, .. } if c.as_str() == CARD))[0].clone();
    s.end_job(&id, json!({}));
    s.settle_actions();
    assert_eq!(s.stage(CARD), Stage::Brief);
}

fn recap_reply() -> Value {
    let mut r = reply("brief-ready", "Plan ready");
    r["hand"]["message"] = json!("- module: brief\n---\nThe plan.");
    r
}

fn open_approve_asks(s: &Sim) -> Vec<mork_types::ask::Ask> {
    s.state
        .asks
        .values()
        .filter(|a| a.open && a.kind == AskKind::ApproveBrief && a.card.as_ref().is_some_and(|c| c.as_str() == CARD))
        .cloned()
        .collect()
}

#[test]
fn specification_prompt_distinguishes_open_answered_and_withdrawn_asks() {
    use mork_core::decide::{Event, JobEnd, SessionSeen};

    let mut s = Sim::new();
    start_brief(&mut s, json!({}));
    let builder = "web-1/builder";
    let mut question = reply("working", "Question");
    question["hand"]["ask"] = json!(true);
    question["hand"]["message"] = json!("Ship the change?");
    s.turn(builder, question.clone());

    let plan = |s: &Sim| mork_core::agents::turns::plan(&s.state, &builder.into(), s.ctx(), false).unwrap().prompt;
    let wake = json!({"say": {"place": "web-1", "text": "Check again"}});
    let ask = s.state.asks.values().find(|a| a.open && a.kind == AskKind::Answer).unwrap().id.clone();
    s.operator(json!({"say": {"place": "web-1", "ask": ask, "text": "Yes"}})).unwrap();
    let answered = plan(&s);
    assert!(
        answered.contains("Your latest ask closed on a reply.\nYou asked: Ship the change?\noperator replied: Yes\n")
    );
    assert!(!answered.contains("replied: Ship the change?"), "the ask's own words read as its reply");
    s.turn(builder, question);

    s.state.agents.get_mut(builder).unwrap().owed = Some(mork_types::state::Owed::Wake);
    let (id, prompt) = s.turn_started_with_argv(builder, &["x"]);
    assert!(prompt.contains("Your latest ask is open: Ship the change?"));
    let mut withdrawal = reply("working", "Withdrawn");
    withdrawal["hand"]["withdraw_ask"] = json!(true);
    s.apply(Event::JobEnded { id, end: JobEnd::Finished { reply: Ok(withdrawal), session: SessionSeen::default() } });
    s.operator(wake).unwrap();
    assert!(plan(&s).contains("Your latest ask is closed: Ship the change?"));
}

fn offer_outline(s: &mut Sim) {
    s.outline(CARD);
    s.turn(&format!("{CARD}/builder"), common::outline_recap());
}

#[test]
fn brief_redraft_preserves_unstaged_caller_changes() {
    let mut s = Sim::new();
    start_brief(&mut s, json!({}));
    offer_outline(&mut s);
    assert!(s.card(CARD).recap);
    assert_eq!(open_approve_asks(&s).len(), 1);

    let mut c = s.card(CARD);
    c.visual = true;
    let mut p = Poster::for_ctx(&s.state, s.ctx());
    assert!(brief::redraft(&mut p, &mut c));
    assert!(c.visual, "redraft must keep unstaged caller changes on the card");
    assert!(c.draft.is_none() && !c.recap);
    assert!(!p.card(&c.id).unwrap().visual, "redraft must not stage a reloaded stale card");
    p.put_card(c);

    let mut d = Decision::default();
    p.finish(&mut d);
    s.state.commit(&d.changes);
    assert!(s.card(CARD).visual);
    assert!(s.card(CARD).draft.is_none());
    assert!(open_approve_asks(&s).is_empty());
}

#[test]
fn visual_toggle_at_brief_keeps_switch_on_waiting_recap() {
    let mut s = Sim::new();
    start_brief(&mut s, json!({}));
    offer_outline(&mut s);
    assert!(s.card(CARD).recap);

    s.operator(json!({"visual": {"card": CARD}})).unwrap();
    let c = s.card(CARD);
    assert!(c.visual, "turning visual on at brief must keep the switch");
    assert!(c.draft.is_none() && !c.recap);
    assert_eq!(c.mock.unwrap().step, MockStep::Open);
    assert!(open_approve_asks(&s).is_empty());

    s.operator(json!({"visual": {"card": CARD, "off": true}})).unwrap();
    offer_outline(&mut s);
    assert!(s.card(CARD).recap);

    s.operator(json!({"visual": {"card": CARD}})).unwrap();
    let c = s.card(CARD);
    assert!(c.visual);
    assert!(c.draft.is_none() && !c.recap);
    assert_eq!(c.mock.unwrap().step, MockStep::Open);
}

#[test]
fn visual_toggle_at_brief_keeps_switch_through_redraft_and_new_offer() {
    let mut s = Sim::new();
    start_brief(&mut s, json!({"visual": true}));
    s.recap(CARD, recap_reply());
    s.operator(json!({"approve": {"card": CARD}})).unwrap();
    assert_eq!(s.card(CARD).mock.unwrap().step, MockStep::Approved);

    // Send back to brief with visual off so a self-sustained outline recap is auto-given while mock stays Approved.
    s.operator(json!({"visual": {"card": CARD, "off": true}})).unwrap();
    s.operator(json!({"brief": {"card": CARD, "words": "Revisit the plan"}})).unwrap();
    offer_outline(&mut s);
    let given = open_approve_asks(&s);
    assert_eq!(given.len(), 1);
    assert!(given[0].given);

    s.operator(json!({"visual": {"card": CARD}})).unwrap();
    let c = s.card(CARD);
    assert!(c.visual);
    assert_eq!(c.mock.unwrap().step, MockStep::Open);
    assert!(!c.recap && c.draft.is_none() && open_approve_asks(&s).is_empty());
    offer_outline(&mut s);
    assert!(s.card(CARD).recap && s.card(CARD).visual);
    let asks = open_approve_asks(&s);
    assert_eq!(asks.len(), 1);
    assert!(!asks[0].given, "visual outline ask must replace the given ask with an ungiven one");
}

#[test]
fn visual_off_on_waiting_deliverable_plan_starts_build_under_outline_approval() {
    let mut s = Sim::new();
    s.config.mork.vite = Some("vite".into());
    start_brief(&mut s, json!({"visual": true}));
    s.recap(CARD, recap_reply());
    assert_eq!(s.stage(CARD), Stage::Brief);
    assert_eq!(open_approve_asks(&s).len(), 1);

    s.operator(json!({"visual": {"card": CARD, "off": true}})).unwrap();
    let c = s.card(CARD);
    assert!(!c.visual && c.stage == Stage::Build && !c.recap);
    assert_eq!(c.mock.unwrap().step, MockStep::Skipped);
    assert!(open_approve_asks(&s).is_empty(), "turning visual off on a waiting deliverable plan closes ApproveBrief");
    assert!(c.plan.as_ref().and_then(|p| p.deliverables[0].approved.as_ref()).is_some());
    assert!(s.owed(&format!("{CARD}/builder")));
}

#[test]
fn nonvisual_build_waits_for_the_room_builders_open_answer() {
    let builder = format!("{CARD}/builder");
    for visual in [false, true] {
        let mut s = Sim::new();
        start_brief(&mut s, json!({"visual": visual}));
        s.outline_approved(CARD);
        let mut question = reply("working", "Question");
        question["hand"]["ask"] = json!(true);
        question["hand"]["message"] = json!("Keep the existing route?");
        question["messages"] = json!([{"to": "orchestrator", "kind": "request", "text": "Check the audit file."}]);
        s.turn(&builder, question);
        let answer = s.state.asks.values().find(|a| a.open && a.kind == AskKind::Answer).unwrap().id.clone();
        s.cmd(
            Sender::Orchestrator("web".into()),
            json!({"say": {"place": CARD, "kind": "response", "text": "No saved file."}}),
        )
        .unwrap();
        s.settle_actions();
        assert!(s.state.asks[&answer].open);

        s.recap(CARD, recap_reply());
        if visual {
            assert_eq!(open_approve_asks(&s).len(), 1);
            s.operator(json!({"visual": {"card": CARD, "off": true}})).unwrap();
        }
        let card = s.card(CARD);
        assert_eq!(card.stage, Stage::Brief, "visual at recap: {visual}");
        assert!(card.draft.is_none() && !card.recap && open_approve_asks(&s).is_empty());
        assert!(card.plan.unwrap().deliverables[0].approved.is_none());
        assert!(s.state.asks[&answer].open);

        s.operator(json!({"say": {"place": CARD, "ask": answer, "text": "Keep the route."}})).unwrap();
        assert!(!s.state.asks[&answer].open);
        s.recap(CARD, recap_reply());
        assert_eq!(s.stage(CARD), Stage::Build);
        assert!(open_approve_asks(&s).is_empty());
    }
}

// fac-982: a report card's foreman reads the same routing rule as a builder, with no level.
#[test]
fn a_foremans_prompt_carries_the_routing_rule_without_a_level() {
    let mut s = Sim::new();
    s.board(CARD, "web");
    s.operator(json!({"start": {"card": CARD, "mode": "report", "difficulty": "2.5"}})).unwrap();
    s.settle_actions();
    let id = s.open_jobs(|p| matches!(p, Purpose::Clone { card: c, .. } if c.as_str() == CARD))[0].clone();
    s.end_job(&id, json!({}));
    s.settle_actions();
    let (_, _, prompt) = s.turn_planned(&format!("{CARD}/foreman"), &["x"]);
    assert!(prompt.contains("the engine routes each ask to the project's orchestrator"), "{prompt}");
    assert!(!prompt.contains("Current level:"), "{prompt}");
}

// fac-649: an orchestrator's answer to a specification holder's own mechanical request keeps its standing recap.

mod common;

use common::{Sim, reply};
use mork_types::ask::{Ask, AskKind};
use mork_types::card::Stage;
use mork_types::job::Live;
use mork_types::state::Sender;
use mork_types::work::Purpose;
use serde_json::json;

const CARD: &str = "web-1";

// why: test helper: a refused start is a test failure.
#[allow(clippy::unwrap_used)]
fn start_brief(s: &mut Sim, card: &str, extra: serde_json::Value) {
    s.board(card, "web");
    let mut start = json!({"card": card, "difficulty": "3.5"});
    if let (Some(dst), Some(src)) = (start.as_object_mut(), extra.as_object()) {
        for (k, v) in src {
            dst.insert(k.clone(), v.clone());
        }
    }
    s.operator(json!({"start": start})).unwrap();
    s.settle_actions();
    let clone = s.open_jobs(|p| matches!(p, Purpose::Clone { card: c, .. } if c.as_str() == card))[0].clone();
    s.end_job(&clone, json!({}));
    s.settle_actions();
    assert_eq!(s.stage(card), Stage::Brief);
}

fn recap_reply() -> serde_json::Value {
    let mut recap = reply("brief-ready", "The plan");
    recap["hand"]["message"] = json!("- where: src\n---\nThe plan.");
    recap
}

// why: test helper: a missing expected ask is a test failure.
#[allow(clippy::unwrap_used)]
fn open_ask(s: &Sim, kind: AskKind) -> &Ask {
    s.state.asks.values().find(|a| a.open && a.kind == kind).unwrap()
}

// why: test helper: setup commands must succeed.
#[allow(clippy::unwrap_used)]
fn ask_orchestrator(s: &mut Sim, card: &str) {
    let mut req = reply("working", "Mechanical check");
    req["messages"] = json!([{
        "to": "orchestrator",
        "kind": "request",
        "text": "Check the external version outside the wall.",
        "images": [],
    }]);
    s.turn(&format!("{card}/builder"), req);
}

#[test]
fn orchestrator_answer_to_mechanical_request_keeps_offered_recap_and_avoids_stall() {
    let mut s = Sim::new();
    start_brief(&mut s, CARD, json!({}));
    ask_orchestrator(&mut s, CARD);

    s.cmd(
        Sender::Agent(format!("{CARD}/builder").into()),
        json!({"say": {"place": CARD, "kind": "request", "text": "Ready for recap"}}),
    )
    .unwrap();
    s.outline(CARD);
    s.turn(&format!("{CARD}/builder"), common::outline_recap());
    assert!(s.card(CARD).draft.is_some() && s.card(CARD).recap);

    s.cmd(Sender::Orchestrator("web".into()), json!({"say": {"place": CARD, "text": "Checked: version 2.1."}}))
        .unwrap();
    assert!(s.card(CARD).draft.is_some(), "mechanical answer must keep the offered draft");
    assert!(s.card(CARD).recap, "mechanical answer must keep the offered recap");

    s.turn(&format!("{CARD}/builder"), reply("working", "Plan ready"));
    assert!(s.card(CARD).draft.is_some() && s.card(CARD).recap);
    assert!(s.card(CARD).stalled.is_none(), "builder replying working after mechanical answer must not stall");
    assert!(open_ask(&s, AskKind::ApproveBrief).open);
}

#[test]
fn orchestrator_answer_to_mechanical_request_keeps_delegated_waiting_recap_and_plan_ask() {
    let mut s = Sim::new();
    start_brief(&mut s, CARD, json!({"self-sustained": true}));
    ask_orchestrator(&mut s, CARD);

    s.cmd(
        Sender::Agent(format!("{CARD}/builder").into()),
        json!({"say": {"place": CARD, "kind": "request", "text": "Ready for recap"}}),
    )
    .unwrap();
    s.outline(CARD);
    s.turn(&format!("{CARD}/builder"), common::outline_recap());
    let plan_id = open_ask(&s, AskKind::ApproveBrief).id.clone();
    assert!(s.state.asks[&plan_id].given);
    assert!(s.card(CARD).recap);

    s.cmd(Sender::Orchestrator("web".into()), json!({"say": {"place": CARD, "text": "Checked: version 2.1."}}))
        .unwrap();
    assert!(s.card(CARD).recap, "mechanical answer must keep delegated waiting recap");
    assert!(s.card(CARD).draft.is_some());
    assert!(s.state.asks[&plan_id].open, "mechanical answer must keep given approve-brief ask open");
    let answer = s.messages(CARD).pop().unwrap();
    assert!(answer.delegated.is_none(), "mechanical answer must not be marked as answering approve-brief");

    s.turn(&format!("{CARD}/builder"), reply("working", "Plan ready"));
    assert!(s.card(CARD).recap);
    assert!(s.state.asks[&plan_id].open);
    assert!(s.card(CARD).stalled.is_none());

    s.cmd(Sender::Orchestrator("web".into()), json!({"say": {"place": CARD, "text": "Split step 2 before approving"}}))
        .unwrap();
    assert!(!s.card(CARD).recap, "follow-up orchestrator message with no pending request withdraws waiting recap");
    assert!(s.card(CARD).draft.is_none());
    assert!(!s.state.asks[&plan_id].open);
    let critique = s.messages(CARD).pop().unwrap();
    assert_eq!(critique.delegated.as_ref(), Some(&plan_id));
}

#[test]
fn unread_mechanical_answer_does_not_reject_recap_while_delegated_answer_does() {
    let mut s = Sim::new();
    start_brief(&mut s, CARD, json!({"self-sustained": true}));
    ask_orchestrator(&mut s, CARD);
    s.cmd(
        Sender::Agent(format!("{CARD}/builder").into()),
        json!({"say": {"place": CARD, "kind": "request", "text": "Proceed"}}),
    )
    .unwrap();
    s.outline(CARD);
    let job = s.turn_started(&format!("{CARD}/builder"));
    s.cmd(Sender::Orchestrator("web".into()), json!({"say": {"place": CARD, "text": "Checked: version 2.1."}}))
        .unwrap();
    s.end_job(&job, common::outline_recap());
    assert!(s.card(CARD).draft.is_some(), "unread mechanical answer must not reject a recap");
    assert!(s.card(CARD).recap);

    let mut delegated = Sim::new();
    start_brief(&mut delegated, CARD, json!({"self-sustained": true}));
    let mut q = reply("working", "Question");
    q["hand"]["message"] = json!("Keep the existing route?");
    q["hand"]["ask"] = json!(true);
    delegated.turn(&format!("{CARD}/builder"), q);
    delegated
        .cmd(
            Sender::Agent(format!("{CARD}/builder").into()),
            json!({"say": {"place": CARD, "kind": "request", "text": "Proceed"}}),
        )
        .unwrap();
    delegated.outline(CARD);
    let job = delegated.turn_started(&format!("{CARD}/builder"));
    delegated
        .cmd(Sender::Orchestrator("web".into()), json!({"say": {"place": CARD, "text": "Yes, keep it."}}))
        .unwrap();
    delegated.end_job(&job, recap_reply());
    assert!(delegated.card(CARD).draft.is_none(), "unread delegated answer must reject a recap");
}

fn ask_question_and_orchestrator(s: &mut Sim, card: &str, options: serde_json::Value) -> mork_types::AskId {
    let mut r = reply("working", "Question and mechanical check");
    r["hand"]["message"] = json!("Keep the existing route?");
    r["hand"]["ask"] = json!(true);
    if options.is_array() {
        r["hand"]["options"] = options;
        r["hand"]["pick"] = json!(1);
        r["hand"]["reason"] = json!("Simpler.");
    }
    r["messages"] = json!([{
        "to": "orchestrator",
        "kind": "request",
        "text": "Check the external audit file outside the wall.",
        "images": [],
    }]);
    s.turn(&format!("{card}/builder"), r);
    let ask_id = open_ask(s, AskKind::Answer).id.clone();
    assert!(s.state.asks[&ask_id].given);
    ask_id
}

#[test]
fn mechanical_response_keeps_open_given_answer_ask_and_followup_closes_it() {
    for kind in [Some("response"), None] {
        let mut s = Sim::new();
        start_brief(&mut s, CARD, json!({"self-sustained": true}));
        let answer_id = ask_question_and_orchestrator(&mut s, CARD, json!(null));

        let mut say = json!({"place": CARD, "text": "No saved file; here are the counts."});
        if let Some(k) = kind {
            say["kind"] = json!(k);
        }
        s.cmd(Sender::Orchestrator("web".into()), json!({"say": say})).unwrap();
        assert!(s.state.asks[&answer_id].open, "mechanical response (kind={kind:?}) must keep given answer ask open");
        let mech = s.messages(CARD).pop().unwrap();
        assert!(mech.delegated.is_none(), "mechanical response must not be marked delegated");

        s.cmd(
            Sender::Orchestrator("web".into()),
            json!({"say": {"place": CARD, "kind": "response", "text": "Yes, keep the route."}}),
        )
        .unwrap();
        assert!(!s.state.asks[&answer_id].open, "follow-up response must close the open given answer ask");
        let followup = s.messages(CARD).pop().unwrap();
        assert_eq!(followup.delegated.as_ref(), Some(&answer_id));
    }
}

#[test]
fn choice_closes_given_answer_ask_without_clearing_unanswered_mechanical_request() {
    let mut s = Sim::new();
    start_brief(&mut s, CARD, json!({"self-sustained": true}));
    let answer_id = ask_question_and_orchestrator(&mut s, CARD, json!(["Keep it", "Remove it"]));

    s.cmd(
        Sender::Orchestrator("web".into()),
        json!({"say": {"place": CARD, "kind": "response", "choice": 1, "text": "Keep it."}}),
    )
    .unwrap();
    assert!(!s.state.asks[&answer_id].open, "--choice must close the open given answer ask");
    let chosen = s.messages(CARD).pop().unwrap();
    assert_eq!(chosen.delegated.as_ref(), Some(&answer_id));

    s.outline(CARD);
    s.turn(&format!("{CARD}/builder"), common::outline_recap());
    let plan_id = open_ask(&s, AskKind::ApproveBrief).id.clone();
    assert!(s.card(CARD).recap);

    // The mechanical request is still unanswered because the --choice message answered the specification ask.
    s.cmd(
        Sender::Orchestrator("web".into()),
        json!({"say": {"place": CARD, "kind": "response", "text": "Checked: no saved file."}}),
    )
    .unwrap();
    assert!(s.card(CARD).recap, "mechanical response after --choice must still keep waiting recap");
    assert!(s.state.asks[&plan_id].open, "mechanical response after --choice must keep approve-brief open");
    let mech = s.messages(CARD).pop().unwrap();
    assert!(mech.delegated.is_none());
}

#[test]
fn mechanical_response_can_also_close_a_given_blocked_ask() {
    let mut s = Sim::new();
    start_brief(&mut s, CARD, json!({"self-sustained": true}));
    let mut blocked = reply("blocked", "Need the audit file");
    blocked["hand"]["message"] = json!("Where is the audit file?");
    blocked["hand"]["ask"] = json!(true);
    blocked["messages"] = json!([{
        "to": "orchestrator",
        "kind": "request",
        "text": "Find the audit file outside the wall.",
        "images": [],
    }]);
    s.turn(&format!("{CARD}/builder"), blocked);
    let blocked_id = open_ask(&s, AskKind::Blocked).id.clone();
    s.operator(json!({"give": {"ask": blocked_id.as_str()}})).unwrap();

    let orchestrator = Sender::Orchestrator("web".into());
    s.cmd(orchestrator.clone(), json!({"say": {"place": CARD, "kind": "response", "text": "The file is in work/."}}))
        .unwrap();
    assert!(!s.state.asks[&blocked_id].open);
    assert_eq!(s.messages(CARD).pop().unwrap().delegated.as_ref(), Some(&blocked_id));

    let mut question = reply("working", "Question");
    question["hand"]["message"] = json!("Keep the existing route?");
    question["hand"]["ask"] = json!(true);
    s.turn(&format!("{CARD}/builder"), question);
    let answer_id = open_ask(&s, AskKind::Answer).id.clone();
    assert!(s.state.asks[&answer_id].given);
    s.cmd(orchestrator, json!({"say": {"place": CARD, "kind": "response", "text": "Keep the route."}})).unwrap();
    assert!(!s.state.asks[&answer_id].open, "the file location already answered the mechanical request");
    assert_eq!(s.messages(CARD).pop().unwrap().delegated.as_ref(), Some(&answer_id));
}

#[test]
fn live_delivered_mechanical_response_keeps_open_given_answer_ask() {
    let mut s = Sim::new();
    start_brief(&mut s, CARD, json!({"self-sustained": true}));
    let answer_id = ask_question_and_orchestrator(&mut s, CARD, json!(null));

    s.cmd(
        Sender::Agent(format!("{CARD}/builder").into()),
        json!({"say": {"place": CARD, "kind": "request", "text": "Continue"}}),
    )
    .unwrap();
    let job = s.turn_started(&format!("{CARD}/builder"));
    s.state.jobs.get_mut(&job).unwrap().spec.live = Some(Live::Claude { session: "live".into() });

    s.cmd(
        Sender::Orchestrator("web".into()),
        json!({"say": {"place": CARD, "kind": "response", "text": "No saved file."}}),
    )
    .unwrap();
    assert!(s.state.asks[&answer_id].open, "live-delivered mechanical response must keep given answer ask open");
    let mech = s.messages(CARD).pop().unwrap();
    assert!(s.state.jobs[&job].delivered.contains(&mech.seq));
    assert!(mech.delegated.is_none());
}

#[test]
fn operator_message_closes_answer_ask_despite_unanswered_mechanical_request() {
    let mut s = Sim::new();
    start_brief(&mut s, CARD, json!({"self-sustained": true}));
    let answer_id = ask_question_and_orchestrator(&mut s, CARD, json!(null));

    s.operator(json!({"say": {"place": CARD, "text": "Keep the existing route."}})).unwrap();
    assert!(!s.state.asks[&answer_id].open, "operator message must still close open answer ask");
}

#[test]
fn orchestrator_request_still_closes_given_answer_ask_while_mechanical_request_open() {
    let mut s = Sim::new();
    start_brief(&mut s, CARD, json!({"self-sustained": true}));
    let answer_id = ask_question_and_orchestrator(&mut s, CARD, json!(null));

    s.cmd(
        Sender::Orchestrator("web".into()),
        json!({"say": {"place": CARD, "kind": "request", "text": "Also drop the fallback path."}}),
    )
    .unwrap();
    assert!(!s.state.asks[&answer_id].open, "orchestrator --kind request keeps its ask-closing behavior");
    let req = s.messages(CARD).pop().unwrap();
    assert_eq!(req.delegated.as_ref(), Some(&answer_id));
}

#[test]
fn mechanical_response_keeps_report_foreman_given_answer_ask_open() {
    let mut s = Sim::new();
    s.board(CARD, "web");
    s.operator(json!({"start": {"card": CARD, "mode": "report", "self-sustained": true, "difficulty": "2.5"}}))
        .unwrap();
    s.settle_actions();
    let clone = s.open_jobs(|p| matches!(p, Purpose::Clone { card: c, .. } if c.as_str() == CARD))[0].clone();
    s.end_job(&clone, json!({}));
    s.settle_actions();

    let mut r = reply("working", "Question and mechanical check");
    r["hand"]["message"] = json!("Include archived branches?");
    r["hand"]["ask"] = json!(true);
    r["messages"] = json!([{
        "to": "orchestrator",
        "kind": "request",
        "text": "Copy the archived list into .git/mork/.",
        "images": [],
    }]);
    s.turn(&format!("{CARD}/foreman"), r);
    let answer_id = open_ask(&s, AskKind::Answer).id.clone();
    assert!(s.state.asks[&answer_id].given);

    s.cmd(
        Sender::Orchestrator("web".into()),
        json!({"say": {"place": CARD, "kind": "response", "text": "Copied to .git/mork/archived.txt."}}),
    )
    .unwrap();
    assert!(s.state.asks[&answer_id].open, "mechanical response must keep foreman's given answer ask open");
    let mech = s.messages(CARD).pop().unwrap();
    assert!(mech.delegated.is_none());
}

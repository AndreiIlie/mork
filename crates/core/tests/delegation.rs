// fac-982: every card gives its seats' questions and blockers, its non-visual outline approval and its red triage ask
// to its project's orchestrator; the reserved asks and the engine's stay the operator's.

mod common;

use common::{Sim, reply};
use mork_core::decide::{Decision, Event, Intent, JobEnd};
use mork_core::messages::wakes;
use mork_core::state::Change;
use mork_types::ask::{Ask, AskKind, Color};
use mork_types::card::Stage;
use mork_types::orchestrator::{OrchestratorEvent, OrchestratorWhat};
use mork_types::protocol::ErrorCode;
use mork_types::state::{MessageKind, Sender};
use mork_types::work::Purpose;
use serde_json::{Value, json};

const CARD: &str = "web-1";

#[test]
fn the_level_commands_and_start_flags_are_gone() {
    for gone in [json!({"delegate": {"card": CARD}}), json!({"auto": {"project": "web"}})] {
        assert!(mork_types::Command::parse(&gone, false).is_err(), "{gone}");
    }
    for flag in ["off", "delegated", "self-sustained"] {
        let mut start = json!({"start": {"card": CARD, "difficulty": "3.5"}});
        start["start"][flag] = json!(true);
        assert!(mork_types::Command::parse(&start, false).is_err(), "{flag}");
    }
}

// why: test helper: a refused start is a test failure.
#[allow(clippy::unwrap_used)]
fn start_brief(s: &mut Sim, card: &str, extra: serde_json::Value) {
    start_card(s, card, extra);
    assert_eq!(s.stage(card), Stage::Brief);
}

// why: test helper: a refused start is a test failure.
#[allow(clippy::unwrap_used)]
fn start_card(s: &mut Sim, card: &str, extra: serde_json::Value) {
    s.config.mork.notifications = true;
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
}

fn offer_outline(s: &mut Sim, card: &str) -> Decision {
    s.outline(card);
    s.turn(&format!("{card}/builder"), common::outline_recap())
}

fn offer_plan(s: &mut Sim, card: &str) -> Decision {
    let mut recap = reply("brief-ready", "The plan");
    recap["hand"]["message"] = json!("- where: src\n---\nThe plan.");
    s.recap(card, recap)
}

fn given_events(d: &Decision) -> Vec<&OrchestratorEvent> {
    d.changes
        .iter()
        .filter_map(|c| match c {
            Change::AddOrchestratorEvent(e) if matches!(e.what, OrchestratorWhat::Given(_)) => Some(e),
            _ => None,
        })
        .collect()
}

fn notifies(d: &Decision, ask: &str) -> bool {
    d.intents.iter().any(|i| matches!(i, Intent::Notify { ask: id } if id.as_str() == ask))
}

// why: test helper: a missing expected ask is a test failure.
#[allow(clippy::unwrap_used)]
fn open_ask(s: &Sim, kind: AskKind) -> &Ask {
    s.state.asks.values().find(|a| a.open && a.kind == kind).unwrap()
}

fn question() -> Value {
    let mut r = reply("working", "Question");
    r["hand"]["message"] = json!("Should we keep the existing route?");
    r["hand"]["ask"] = json!(true);
    r
}

fn blocker() -> Value {
    let mut r = reply("blocked", "Need credentials");
    r["hand"]["message"] = json!("Please add the staging key");
    r["hand"]["ask"] = json!(true);
    r
}

// A routed ask as its opening decision leaves it: given, on the stream once, with no desktop notice.
fn assert_routed(s: &Sim, d: &Decision, kind: AskKind, what: &str) {
    let ask = open_ask(s, kind);
    assert!(ask.given, "{what}: must be given to the orchestrator");
    assert!(!ask.notice && !notifies(d, ask.id.as_str()), "{what}: must send no desktop notice");
    let givens = given_events(d);
    assert_eq!(givens.len(), 1, "{what}");
    assert_eq!(wakes::line(&givens[0].what), Some(format!("ask given to you: {}", ask.id)), "{what}");
}

#[test]
fn a_seats_question_and_blocker_are_given_without_notice_on_every_card() {
    // Neither wake setting is configured here: routing and the answerer never read them.
    for reply in [question(), blocker()] {
        let kind = if reply["outcome"] == "blocked" { AskKind::Blocked } else { AskKind::Answer };
        let mut s = Sim::new();
        start_brief(&mut s, CARD, json!({}));
        let d = s.turn(&format!("{CARD}/builder"), reply.clone());
        assert_routed(&s, &d, kind, "a full card");
        assert_eq!(mork_core::views::status::card_light(&s.state, &s.card(CARD)), Some(Color::Grey));
        answer(&mut s, CARD, kind);

        let mut s = Sim::new();
        start_card(&mut s, CARD, json!({"mode": "report"}));
        let d = s.turn(&format!("{CARD}/foreman"), reply.clone());
        assert_routed(&s, &d, kind, "a report card");
        answer(&mut s, CARD, kind);

        let mut s = Sim::new();
        to_round_asked(&mut s);
        let rc = s.review_card(CARD);
        let d = s.turn(&format!("{rc}/foreman"), reply);
        assert_routed(&s, &d, kind, "a review card");
        answer(&mut s, &rc, kind);
    }
}

fn answer(s: &mut Sim, card: &str, kind: AskKind) {
    let id = open_ask(s, kind).id.clone();
    let mut say = json!({"place": card, "text": "Keep it."});
    if kind == AskKind::Answer {
        say["ask"] = json!(id);
    }
    assert!(s.cmd(Sender::Orchestrator("web".into()), json!({"say": say})).is_ok());
    assert!(!s.state.asks[&id].open, "{kind:?}: the orchestrator's answer closes it");
    assert_eq!(s.messages(card).last().and_then(|m| m.delegated.as_ref()), Some(&id));
}

#[test]
fn merge_and_done_open_without_being_given() {
    let mut s = Sim::new();
    start_brief(&mut s, CARD, json!({}));
    for kind in [AskKind::Merge, AskKind::Done] {
        let ask = Ask::new("ask".into(), CARD, Some(CARD.into()), kind, Color::Yellow, "Ready");
        let mut d = Decision::default();
        d.changes.push(Change::PutAsk(ask));
        mork_core::messages::streams::record(&s.state, &mut d, s.ctx());
        assert!(
            d.changes.iter().any(
                |c| matches!(c, Change::AddOrchestratorEvent(e) if matches!(e.what, OrchestratorWhat::AskOpened(_)))
            )
        );
        mork_core::messages::delegate::give_opened(&s.state, &mut d, 1);
        assert!(given_events(&d).is_empty());
        assert!(!d.changes.iter().any(|c| matches!(c, Change::PutAsk(a) if a.given)));
    }
}

#[test]
fn a_non_visual_outline_is_the_orchestrators_and_a_visual_one_the_operators_alone() {
    let mut s = Sim::new();
    start_brief(&mut s, CARD, json!({}));
    let d = offer_outline(&mut s, CARD);
    assert_eq!(s.stage(CARD), Stage::Brief, "an outline never approves itself");
    assert_routed(&s, &d, AskKind::ApproveBrief, "a non-visual outline");
    for other in [Sender::Orchestrator("ex".into()), Sender::Agent(format!("{CARD}/builder").into())] {
        let err = s.cmd(other, json!({"approve": {"card": CARD}})).unwrap_err();
        assert_eq!(err.code, ErrorCode::Buzz);
    }
    s.cmd(Sender::Orchestrator("web".into()), json!({"approve": {"card": CARD}})).unwrap();
    assert_eq!(s.stage(CARD), Stage::Brief);
    offer_plan(&mut s, CARD);
    assert_eq!(s.stage(CARD), Stage::Build, "non-visual deliverable proceeds under the outline approval");
    let approved = s
        .messages(CARD)
        .into_iter()
        .any(|m| m.text.contains("orchestrator:web, on the operator's delegation, approved"));
    assert!(approved, "the approval keeps the orchestrator's attribution");

    // The operator may still approve an outline that is the orchestrator's.
    let mut s = Sim::new();
    start_brief(&mut s, CARD, json!({}));
    offer_outline(&mut s, CARD);
    s.operator(json!({"approve": {"card": CARD}})).unwrap();

    let mut s = Sim::new();
    s.config.mork.vite = Some("vite".into());
    start_brief(&mut s, CARD, json!({"visual": true}));
    let d = offer_plan(&mut s, CARD);
    assert_eq!(s.stage(CARD), Stage::Brief);
    let ask = open_ask(&s, AskKind::ApproveBrief);
    assert!(!ask.given, "a visual card's plan ask is never given");
    assert!(notifies(&d, ask.id.as_str()) && given_events(&d).is_empty());
    let id = ask.id.clone();
    let err = s.cmd(Sender::Orchestrator("web".into()), json!({"approve": {"card": CARD}})).unwrap_err();
    assert_eq!(err.code, ErrorCode::Buzz);
    for cmd in ["give", "opinion"] {
        assert!(s.operator(json!({cmd: {"ask": id.as_str()}})).is_err(), "{cmd}: a visual plan is reserved");
    }
}

#[test]
fn own_project_orchestrator_words_withdraw_a_waiting_outline() {
    let mut s = Sim::new();
    start_brief(&mut s, CARD, json!({}));
    offer_outline(&mut s, CARD);
    let ask_id = open_ask(&s, AskKind::ApproveBrief).id.clone();

    let other = Sender::Orchestrator("ex".into());
    s.cmd(other, json!({"say": {"place": CARD, "text": "Other project note"}})).unwrap();
    assert!(s.card(CARD).recap, "another project's orchestrator leaves a waiting outline waiting");
    assert!(s.state.asks[&ask_id].open);

    let own = Sender::Orchestrator("web".into());
    s.cmd(own, json!({"say": {"place": CARD, "text": "Split step 2 before approving"}})).unwrap();
    assert!(!s.card(CARD).recap, "the card's project's orchestrator withdraws its outline");
    assert!(s.card(CARD).draft.is_none());
    assert!(!s.state.asks[&ask_id].open);
    let last = s.messages(CARD).pop().unwrap();
    assert_eq!(last.delegated.as_ref(), Some(&ask_id));
}

#[test]
fn visual_off_on_a_waiting_outline_gives_it_without_the_mock_link() {
    let mut s = Sim::new();
    s.config.mork.vite = Some("vite".into());
    start_brief(&mut s, CARD, json!({"visual": true}));
    offer_outline(&mut s, CARD);
    let old = open_ask(&s, AskKind::ApproveBrief);
    let stale = old.id.clone();
    assert!(!old.given);
    assert!(old.text.contains("mock:"));

    let d = s.apply(Event::Command {
        from: Sender::Operator,
        cmd: serde_json::from_value(json!({"visual": {"card": CARD, "off": true}})).unwrap(),
    });
    assert_eq!(s.stage(CARD), Stage::Brief);
    let next = open_ask(&s, AskKind::ApproveBrief);
    assert!(next.given && !notifies(&d, next.id.as_str()));
    assert!(!next.text.contains("mock:"), "re-offered outline ask must drop the mock link: {}", next.text);
    assert_eq!(given_events(&d).len(), 1);
    let current = next.id.clone();
    assert_ne!(stale, current);
    assert!(s.operator(json!({"approve": {"card": CARD, "ask": stale}})).is_err());
    s.operator(json!({"approve": {"card": CARD, "ask": current}})).unwrap();
}

#[test]
fn an_engine_ask_stays_the_operators_and_asks_the_orchestrator_for_help() {
    let mut s = Sim::new();
    start_brief(&mut s, CARD, json!({}));
    let id = s.turn_started(&format!("{CARD}/builder"));
    let d = s.apply(Event::JobEnded { id, end: JobEnd::Failed { words: "boom".into() } });
    let err = open_ask(&s, AskKind::Error);
    assert!(!err.given, "engine asks are never given by the engine");
    assert!(notifies(&d, err.id.as_str()));
    assert!(given_events(&d).is_empty());
    assert!(s.engine_to(CARD, "orchestrator").iter().any(|m| m.headline == "Handle an engine ask"));
    // His own `give` still hands it over, and `opinion` asks advice on it.
    let id = err.id.clone();
    s.operator(json!({"opinion": {"ask": id.as_str()}})).unwrap();
    s.operator(json!({"give": {"ask": id.as_str()}})).unwrap();
    assert!(s.state.asks[&id].given);
}

#[test]
fn give_and_opinion_are_refused_on_routed_and_reserved_asks() {
    let mut s = Sim::new();
    start_brief(&mut s, CARD, json!({}));
    s.turn(&format!("{CARD}/builder"), question());
    let routed = open_ask(&s, AskKind::Answer).id.clone();
    for cmd in ["give", "opinion"] {
        assert!(s.operator(json!({cmd: {"ask": routed.as_str()}})).is_err(), "{cmd}: it is the orchestrator's already");
    }
    // One open ask of each kind alone, so a refusal is that kind's.
    let reserved = [AskKind::Mock, AskKind::Merge, AskKind::ApprovePr, AskKind::Door, AskKind::Held];
    for kind in reserved.into_iter().chain([AskKind::Done]) {
        let id = mork_types::AskId::new(format!("{CARD}/test/{kind:?}"));
        let ask = Ask::new(id.clone(), CARD, Some(CARD.into()), kind, Color::Yellow, "An ask");
        s.state.asks.insert(id.clone(), ask);
        for cmd in ["opinion", "give"] {
            let taken = s.operator(json!({cmd: {"ask": id.as_str()}})).is_ok();
            assert_eq!(taken, kind == AskKind::Done, "{cmd} on a {kind:?} ask");
        }
        s.state.asks.remove(&id);
    }
}

// why: test helper: setup commands must succeed.
#[allow(clippy::unwrap_used)]
fn to_round_asked(s: &mut Sim) {
    start_brief(s, CARD, json!({}));
    offer_outline(s, CARD);
    s.cmd(Sender::Orchestrator("web".into()), json!({"approve": {"card": CARD}})).unwrap();
    offer_plan(s, CARD);
    s.settle_actions();
    s.built(CARD, "h1", "base1");
    s.checks(CARD, 0, &[]);
    s.candidate(CARD);
    s.round_asked(CARD);
}

fn to_round_failed(s: &mut Sim, findings: &[serde_json::Value]) {
    to_round_asked(s);
    s.round_ends(CARD, &[], findings);
    s.proofs_copied();
}

#[test]
fn an_ordinary_failed_review_round_goes_straight_to_the_builder() {
    let finding = json!({"file": "src/a.rs", "line": 3, "summary": "src/a.rs is wrong", "proof": "a proof"});
    let mut s = Sim::new();
    to_round_failed(&mut s, std::slice::from_ref(&finding));
    let d = s.suite(CARD, 0);
    assert!(s.card(CARD).triage.is_none(), "an ordinary failed round opens no triage");
    assert!(!s.state.asks.values().any(|a| a.open && a.kind == AskKind::Triage));
    assert!(given_events(&d).is_empty(), "an ordinary failed round wakes no orchestrator");
    let refused = s.cmd(Sender::Orchestrator("web".into()), json!({"triage": {"card": CARD, "fix": ["1"]}}));
    assert_eq!(refused.unwrap_err().code, ErrorCode::Buzz, "with no red ask open, triage is not the orchestrator's");
    s.imported(CARD);
    let req = s.engine_to(CARD, "builder").into_iter().rfind(|m| m.kind == MessageKind::Request).unwrap();
    assert!(req.text.contains("1. (#1) [yours to decide] src/a.rs:3: src/a.rs is wrong"), "{}", req.text);
    assert!(!req.text.contains("Triaged by"), "{}", req.text);
    let rc = s.review_card(CARD);
    s.cmd(Sender::Agent(format!("{CARD}/builder").into()), json!({"resolve": {"card": rc, "n": 1, "declined": true}}))
        .unwrap();
}

#[test]
fn a_failed_round_and_suite_failure_combine_into_one_builder_request() {
    let finding = json!({"file": "src/a.rs", "line": 3, "summary": "Broken check", "proof": "a proof"});
    let mut s = Sim::new();
    to_round_failed(&mut s, std::slice::from_ref(&finding));
    let reqs_before = s.engine_to(CARD, "builder").into_iter().filter(|m| m.kind == MessageKind::Request).count();
    assert!(!s.owed(&format!("{CARD}/builder")), "failed round must still wait for suite");

    let d = s.suite(CARD, 1);
    assert!(s.card(CARD).triage.is_none());
    assert!(given_events(&d).is_empty());
    s.imported(CARD);
    let reqs: Vec<_> = s.engine_to(CARD, "builder").into_iter().filter(|m| m.kind == MessageKind::Request).collect();
    assert_eq!(reqs.len(), reqs_before + 1);
    let last = reqs.last().unwrap();
    assert!(last.text.contains("1. (#1) [yours to decide] src/a.rs:3: Broken check"), "{}", last.text);
    assert!(last.text.contains("The suite failed (exit 1)"), "{}", last.text);
}

#[test]
fn a_failed_round_outside_verification_dispatches_directly() {
    let finding = json!({"file": "src/a.rs", "line": 3, "summary": "Single nit", "proof": "a proof"});
    let mut d = Sim::new();
    to_round_asked(&mut d);
    let c = d.state.cards.get_mut(&mork_types::CardId::new(CARD)).unwrap();
    c.stage = Stage::Build;
    c.landing = None;
    d.round_ends(CARD, &[], std::slice::from_ref(&finding));
    d.proofs_copied();
    assert!(d.card(CARD).triage.is_none());
    assert!(!d.state.asks.values().any(|a| a.open && a.kind == AskKind::Triage));
    let req = d.engine_to(CARD, "builder").into_iter().rfind(|m| m.kind == MessageKind::Request).unwrap();
    assert_eq!(req.headline, "Review round 1 failed");
    assert!(req.text.contains("1. (#1) [yours to decide] src/a.rs:3: Single nit"), "{}", req.text);
    assert!(!req.text.contains("Triaged by"), "{}", req.text);
}

// why: these transitions establish the previously approved mock for the next plan.
#[allow(clippy::unwrap_used)]
fn planning_with_visual_off(rebrief: bool) -> Sim {
    let mut s = Sim::new();
    s.config.mork.vite = Some("vite".into());
    start_brief(&mut s, CARD, json!({"visual": true}));
    let builder = Sender::Agent(format!("{CARD}/builder").into());
    s.cmd(
        builder.clone(),
        json!({"deliverables": {"card": CARD, "names": [
            "First | First screen | reasoning=3.5",
            "Next | Next screen | reasoning=3.5"
        ]}}),
    )
    .unwrap();
    offer_plan(&mut s, CARD);
    s.operator(json!({"approve": {"card": CARD}})).unwrap();
    s.operator(json!({"visual": {"card": CARD, "off": true}})).unwrap();
    if rebrief {
        s.operator(json!({"brief": {"card": CARD}})).unwrap();
        s.cmd(builder, json!({"deliverables": {"card": CARD, "names": ["Next | Next screen | reasoning=3.5"]}}))
            .unwrap();
    } else {
        finish_first(&mut s);
    }
    assert_eq!(s.card(CARD).mock.unwrap().step, mork_types::card::MockStep::Approved);
    s
}

// The first deliverable's `built` hands the next its handoff; its capture rolls the card back to brief.
fn finish_first(s: &mut Sim) {
    let mut done = reply("built", "First screen built");
    done["review"] = Value::Null;
    done["handoff"] = json!("The first screen is in src/a.rs.");
    s.turn(&format!("{CARD}/builder"), done);
    s.take(CARD, "first", "base1", &["src/a.rs"]);
    assert_eq!(s.stage(CARD), Stage::Brief);
}

fn revised_visual_offer(s: &mut Sim, link: &str) -> Value {
    let mut revised = reply("brief-ready", "Revised plan");
    revised["hand"]["message"] = json!("Add the second screen to the shared mock.");
    let d = s.recap(CARD, revised);
    let next = open_ask(s, AskKind::ApproveBrief);
    assert!(!next.given && next.notice);
    assert!(notifies(&d, next.id.as_str()) && given_events(&d).is_empty());
    assert!(next.text.contains(&format!("mock: {link}")));
    json!({"approve": {"card": CARD, "ask": next.id}})
}

#[test]
fn visual_on_over_approved_mock_at_brief_replaces_the_offer_with_a_new_recap() {
    for rebrief in [false, true] {
        let mut s = planning_with_visual_off(rebrief);
        let port = s.card(CARD).mock.unwrap().port.unwrap();
        let link = format!("http://{CARD}.localhost:{port}/");
        let stale = if rebrief {
            offer_outline(&mut s, CARD);
            let old = open_ask(&s, AskKind::ApproveBrief);
            assert!(old.given);
            Some(json!({"approve": {"card": CARD, "ask": old.id}}))
        } else {
            None
        };

        s.operator(json!({"visual": {"card": CARD}})).unwrap();
        assert!(mork_core::lifecycle::mock::writes(&s.card(CARD)));
        assert_eq!(s.card(CARD).mock.unwrap().port, Some(port));
        assert!(s.card(CARD).draft.is_none());
        assert!(!s.state.asks.values().any(|a| a.open && a.kind == AskKind::ApproveBrief));
        if let Some(click) = stale.clone() {
            assert!(s.operator(click).is_err());
        }
        let request = s.engine_to(CARD, "builder").pop().unwrap();
        assert_eq!(request.kind, MessageKind::Request);
        assert!(request.text.contains(&link) && !request.text.contains("update the screens"), "{}", request.text);
        if !rebrief {
            let (_, _, prompt) = s.turn_planned(&format!("{CARD}/builder"), &["x"]);
            assert_eq!(prompt.matches("update the screens Next changes").count(), 1, "{prompt}");
        }

        let current = revised_visual_offer(&mut s, &link);
        if let Some(click) = stale {
            assert!(s.operator(click).is_err());
        }
        s.operator(current).unwrap();
        assert_eq!(s.stage(CARD), Stage::Build);
        assert_eq!(s.card(CARD).mock.unwrap().step, mork_types::card::MockStep::Approved);
    }
}

#[test]
fn turning_visual_on_with_a_shared_mock_withdraws_in_flight_planning() {
    let mut s = planning_with_visual_off(false);
    let old = s.turn_started(&format!("{CARD}/builder"));
    s.operator(json!({"visual": {"card": CARD}})).unwrap();
    let answer = reply("brief-ready", "Old plan");
    s.apply(Event::JobEnded { id: old, end: JobEnd::Finished { reply: Ok(answer), session: Default::default() } });
    assert!(s.card(CARD).draft.is_none());
    assert!(s.operator(json!({"approve": {"card": CARD}})).is_err());
    assert!(mork_core::lifecycle::mock::writes(&s.card(CARD)));
    offer_plan(&mut s, CARD);
    s.operator(json!({"approve": {"card": CARD}})).unwrap();
}

#[test]
fn orchestrator_plan_correction_marks_approve_brief_over_other_given_asks() {
    let mut s = Sim::new();
    start_brief(&mut s, CARD, json!({}));
    let mut question = reply("working", "Question");
    question["hand"]["message"] = json!("Keep the existing route?");
    question["hand"]["ask"] = json!(true);
    s.turn(&format!("{CARD}/builder"), question);
    let answer_id = open_ask(&s, AskKind::Answer).id.clone();
    assert!(s.state.asks[&answer_id].given);

    s.cmd(
        Sender::Agent(format!("{CARD}/builder").into()),
        json!({"say": {"place": CARD, "kind": "request", "text": "Wake without closing"}}),
    )
    .unwrap();
    offer_outline(&mut s, CARD);
    let plan_id = open_ask(&s, AskKind::ApproveBrief).id.clone();
    assert!(s.state.asks[&answer_id].open);

    s.cmd(
        Sender::Agent(format!("{CARD}/builder").into()),
        json!({"say": {"place": CARD, "kind": "request", "text": "Wake without withdrawing"}}),
    )
    .unwrap();
    let mut blocked = reply("blocked", "Need access");
    blocked["hand"]["message"] = json!("Grant access");
    blocked["hand"]["ask"] = json!(true);
    s.turn(&format!("{CARD}/builder"), blocked);
    let blocked_id = open_ask(&s, AskKind::Blocked).id.clone();
    assert!(s.card(CARD).recap);

    s.cmd(Sender::Orchestrator("web".into()), json!({"say": {"place": CARD, "text": "Adjust step 1"}})).unwrap();
    assert!(!s.card(CARD).recap);
    assert!(!s.state.asks[&plan_id].open);
    assert!(!s.state.asks[&answer_id].open);
    assert!(!s.state.asks[&blocked_id].open);
    let last = s.messages(CARD).pop().unwrap();
    assert_eq!(last.delegated.as_ref(), Some(&plan_id));
}

#[test]
fn cross_project_orchestrator_cannot_close_or_choose_given_asks() {
    let mut s = Sim::new();
    start_brief(&mut s, CARD, json!({}));
    let mut question = reply("working", "Question");
    question["hand"]["message"] = json!("Keep the existing route?");
    question["hand"]["ask"] = json!(true);
    question["hand"]["options"] = json!(["Keep it", "Remove it"]);
    question["hand"]["pick"] = json!(1);
    question["hand"]["reason"] = json!("Simpler.");
    s.turn(&format!("{CARD}/builder"), question);
    let answer_id = open_ask(&s, AskKind::Answer).id.clone();
    assert!(s.state.asks[&answer_id].given);

    for foreign in ["ex", "mork"] {
        let sender = Sender::Orchestrator(foreign.into());
        let err = s
            .cmd(sender.clone(), json!({"say": {"place": CARD, "text": "Pick 1", "ask": answer_id, "choice": 1}}))
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::Refused, "{foreign}: --choice must be refused on another project's card");

        s.cmd(sender, json!({"say": {"place": CARD, "text": "Foreign note"}})).unwrap();
        assert!(s.state.asks[&answer_id].open, "{foreign}: must not close another project's auto-given answer ask");
        let last = s.messages(CARD).pop().unwrap();
        assert!(last.delegated.is_none(), "{foreign}: must not mark message delegated");
    }

    // Also holds during live delivery (when the target seat has a running job).
    let _job = s.turn_started(&format!("{CARD}/builder"));
    s.cmd(Sender::Orchestrator("ex".into()), json!({"say": {"place": CARD, "text": "Foreign live note"}})).unwrap();
    assert!(s.state.asks[&answer_id].open, "live delivery from another project's orchestrator must not close ask");
    let last = s.messages(CARD).pop().unwrap();
    assert!(last.delegated.is_none());

    s.cmd(
        Sender::Orchestrator("web".into()),
        json!({"say": {"place": CARD, "text": "Keep it", "ask": answer_id, "choice": 1}}),
    )
    .unwrap();
    assert!(!s.state.asks[&answer_id].open, "own project's orchestrator closes the given answer ask");
    let last = s.messages(CARD).pop().unwrap();
    assert_eq!(last.delegated.as_ref(), Some(&answer_id));
}

// why: test helper: a `say` that doesn't parse is a test failure.
#[allow(clippy::unwrap_used)]
fn tell(s: &mut Sim, from: &str, place: &str, to: &str, kind: &str) -> Decision {
    let text = "One totals table: a second would add a join to every read.";
    let cmd = json!({"say": {"place": place, "to": to, "kind": kind, "text": text}});
    let cmd = mork_types::Command::parse(&cmd, false).unwrap();
    s.apply(Event::Command { from: Sender::Agent(from.into()), cmd })
}

// Why a decision was refused: empty for one that wasn't, which no refusal's words match.
fn refusal(d: &Decision) -> String {
    d.answer.clone().and_then(Result::err).map(|e| e.message).unwrap_or_default()
}

const HAND_ONLY: &str = "raise work questions and blockers in your flagged hand for the project's orchestrator";

// fac-982: the default update is gone, so a builder's words to the operator are refused as every seat's are.
#[test]
fn a_builders_update_to_the_operator_is_refused_at_brief() {
    let builder = format!("{CARD}/builder");
    let mut s = Sim::new();
    start_brief(&mut s, CARD, json!({}));
    s.turn(&builder, reply("working", "Scouting"));
    let posted = s.messages(CARD).len();
    for (to, kind) in [("operator", "update"), ("operator", "request"), ("room", "update")] {
        assert!(refusal(&tell(&mut s, &builder, CARD, to, kind)).contains(HAND_ONLY), "{to} {kind}");
    }
    assert_eq!(s.messages(CARD).len(), posted, "a refused update posts nothing");
}

// why: test helper: a missing expected message is a test failure.
#[allow(clippy::unwrap_used)]
fn last(s: &Sim, place: &str, pick: impl Fn(&mork_types::state::Message) -> bool) -> mork_types::state::Message {
    s.messages(place).into_iter().rfind(|m| pick(m)).unwrap()
}

// A full card's room repeats no outline, sketch or approved plan: its builder leads the design (fac-979, fac-982).
#[test]
fn a_full_cards_room_folds_its_outline_and_repeats_no_sketch_or_approved_plan() {
    let builder = format!("{CARD}/builder");
    let mut s = Sim::new();
    start_brief(&mut s, CARD, json!({}));
    let cut =
        json!({"deliverables": {"card": CARD, "names": ["Implementation | Implement the change | reasoning=3.5"]}});
    let outline = |m: &mork_types::state::Message| m.text.starts_with("deliverables: 1");
    // The operator's own cut is his message in the room; only the builder's is addressed to it, which folds it.
    s.operator(cut.clone()).unwrap();
    assert_eq!(last(&s, CARD, outline).to, None);
    s.cmd(Sender::Agent(builder.as_str().into()), cut).unwrap();
    assert_eq!(last(&s, CARD, outline).to.as_deref(), Some("builder"));

    let mut recap = common::outline_recap();
    recap["hand"]["changes"] = json!(["The page shows each month's total."]);
    s.turn(&builder, recap);
    let sketch = "What changes\n- The page shows each month's total.";
    let hand = last(&s, CARD, |m| m.kind == MessageKind::Hand);
    assert_eq!(hand.text, "The outline: one deliverable.");
    assert!(hand.hand.is_some_and(|h| h.sketch().is_some()), "the hand keeps its sketch");
    assert!(s.card(CARD).draft.is_some_and(|d| d.starts_with(sketch)), "the card keeps the sketch");

    s.operator(json!({"approve": {"card": CARD}})).unwrap();
    s.settle_actions();
    offer_plan(&mut s, CARD);
    s.settle_actions();
    assert_eq!(s.stage(CARD), Stage::Build);
    let approved = last(&s, CARD, |m| m.headline == format!("{CARD}'s deliverable plan is approved"));
    assert_eq!(approved.text, format!("the operator approved Implementation on {CARD}."));
}

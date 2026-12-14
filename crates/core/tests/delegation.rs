// fac-669, fac-962: a self-sustained card auto-gives its seat and non-visual plan asks to the project's orchestrator;
// a delegated card keeps them the operator's and only loops its failed review rounds by itself.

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
fn a_seat_cannot_select_delegation_at_start() {
    for flag in ["off", "delegated", "self-sustained"] {
        let mut s = Sim::new();
        s.board(CARD, "web");
        let mut command = json!({"start": {"card": CARD, "difficulty": "3.5"}});
        command["start"][flag] = json!(true);
        let err = s.cmd(Sender::Agent("web-2/builder".into()), command).unwrap_err();
        assert_eq!(err.code, ErrorCode::Buzz);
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

#[test]
fn answer_asks_are_auto_given_without_notice_when_self_sustained_and_notified_below_it() {
    for (extra, given) in
        [(json!({}), false), (json!({"delegated": true}), false), (json!({"self-sustained": true}), true)]
    {
        let mut s = Sim::new();
        start_brief(&mut s, CARD, extra.clone());
        let mut r = reply("working", "Question");
        r["hand"]["message"] = json!("Should we keep the existing route?");
        r["hand"]["ask"] = json!(true);
        let d = s.turn(&format!("{CARD}/builder"), r);
        let ask = open_ask(&s, AskKind::Answer);
        let givens = given_events(&d);
        let light = mork_core::views::status::card_light(&s.state, &s.card(CARD));
        if given {
            assert_eq!(light, Some(Color::Grey));
            assert!(ask.given, "{extra}: answer ask must be auto-given");
            assert!(!ask.notice, "{extra}: auto-given ask must not claim a desktop notice");
            assert!(!notifies(&d, ask.id.as_str()), "{extra}: auto-given ask must drop Notify intent");
            assert_eq!(givens.len(), 1);
            assert_eq!(
                wakes::line(&s.state, &givens[0].what).as_deref(),
                Some(format!("ask given to you (self-sustained): {}", ask.id).as_str())
            );
        } else {
            assert_eq!(light, Some(Color::Yellow));
            assert!(!ask.given, "{extra}: answer ask must not be given");
            assert!(ask.notice, "{extra}: answer ask must keep desktop notice");
            assert!(notifies(&d, ask.id.as_str()), "{extra}: answer ask must emit Notify intent");
            assert!(givens.is_empty());
        }
    }
}

#[test]
fn only_a_self_sustained_non_visual_plan_is_given_and_a_visual_plan_stays_operators() {
    let mut s = Sim::new();
    start_brief(&mut s, CARD, json!({"self-sustained": true}));
    let d = offer_outline(&mut s, CARD);
    assert_eq!(s.stage(CARD), Stage::Brief, "a self-sustained outline must not self-approve");
    let ask = open_ask(&s, AskKind::ApproveBrief);
    assert!(ask.given);
    assert!(!ask.notice);
    assert!(!notifies(&d, ask.id.as_str()));
    assert_eq!(given_events(&d).len(), 1);
    s.cmd(Sender::Orchestrator("web".into()), json!({"approve": {"card": CARD}})).unwrap();
    assert_eq!(s.stage(CARD), Stage::Brief);
    offer_plan(&mut s, CARD);
    assert_eq!(s.stage(CARD), Stage::Build, "non-visual deliverable proceeds under the outline approval");
    let approved = s
        .messages(CARD)
        .into_iter()
        .any(|m| m.text.contains("orchestrator:web, on the operator's delegation, approved"));
    assert!(approved, "approval must be announced as orchestrator's on the operator's delegation");

    let mut s = Sim::new();
    start_brief(&mut s, CARD, json!({"delegated": true}));
    let d = offer_outline(&mut s, CARD);
    let ask = open_ask(&s, AskKind::ApproveBrief);
    assert!(!ask.given && ask.notice, "a delegated card's outline ask stays the operator's");
    assert!(notifies(&d, ask.id.as_str()) && given_events(&d).is_empty());
    let err = s.cmd(Sender::Orchestrator("web".into()), json!({"approve": {"card": CARD}})).unwrap_err();
    assert_eq!(err.code, ErrorCode::Buzz);
    s.operator(json!({"approve": {"card": CARD}})).unwrap();
    offer_plan(&mut s, CARD);
    assert_eq!(s.stage(CARD), Stage::Build);

    let mut s = Sim::new();
    s.config.mork.vite = Some("vite".into());
    start_brief(&mut s, CARD, json!({"self-sustained": true, "visual": true}));
    let d = offer_plan(&mut s, CARD);
    assert_eq!(s.stage(CARD), Stage::Brief);
    let ask = open_ask(&s, AskKind::ApproveBrief);
    assert!(!ask.given, "visual card's plan ask must never be given");
    assert!(notifies(&d, ask.id.as_str()), "visual card's plan ask keeps its desktop notice");
    let err = s.cmd(Sender::Orchestrator("web".into()), json!({"approve": {"card": CARD}})).unwrap_err();
    assert_eq!(err.code, ErrorCode::Buzz);
}

#[test]
fn own_project_orchestrator_words_withdraw_a_given_plan_and_leave_ungiven_waiting() {
    let mut s = Sim::new();
    start_brief(&mut s, CARD, json!({"self-sustained": true}));
    offer_outline(&mut s, CARD);
    let ask_id = open_ask(&s, AskKind::ApproveBrief).id.clone();

    let other = Sender::Orchestrator("ex".into());
    s.cmd(other, json!({"say": {"place": CARD, "text": "Other project note"}})).unwrap();
    assert!(s.card(CARD).recap, "another project's orchestrator leaves a waiting outline waiting");
    assert!(s.state.asks[&ask_id].open);

    let own = Sender::Orchestrator("web".into());
    s.cmd(own, json!({"say": {"place": CARD, "text": "Split step 2 before approving"}})).unwrap();
    assert!(!s.card(CARD).recap, "own-project orchestrator holding the given outline ask withdraws it");
    assert!(s.card(CARD).draft.is_none());
    assert!(!s.state.asks[&ask_id].open);
    let last = s.messages(CARD).pop().unwrap();
    assert_eq!(last.delegated.as_ref(), Some(&ask_id));

    let mut off = Sim::new();
    start_brief(&mut off, CARD, json!({}));
    offer_outline(&mut off, CARD);
    let ungiven_id = open_ask(&off, AskKind::ApproveBrief).id.clone();
    off.cmd(Sender::Orchestrator("web".into()), json!({"say": {"place": CARD, "text": "Note while ungiven"}})).unwrap();
    assert!(off.card(CARD).recap, "ungiven outline ask stays waiting through orchestrator words");
    assert!(off.state.asks[&ungiven_id].open);
    let msg = off.messages(CARD).pop().unwrap();
    assert!(msg.delegated.is_none());
}

// why: test helper: a refused level change is a test failure.
#[allow(clippy::unwrap_used)]
fn set_level(s: &mut Sim, level: Value) -> Decision {
    let mut delegate = json!({"card": CARD});
    if let (Some(dst), Some(src)) = (delegate.as_object_mut(), level.as_object()) {
        dst.extend(src.clone());
    }
    let cmd = serde_json::from_value(json!({"delegate": delegate})).unwrap();
    s.apply(Event::Command { from: Sender::Operator, cmd })
}

#[test]
fn only_reaching_self_sustained_gives_waiting_asks_and_gives_each_once() {
    let mut s = Sim::new();
    start_brief(&mut s, CARD, json!({}));
    offer_outline(&mut s, CARD);
    let plan_ask = open_ask(&s, AskKind::ApproveBrief).id.clone();
    assert!(!s.state.asks[&plan_ask].given);

    let delegated = set_level(&mut s, json!({}));
    assert_eq!(s.card(CARD).delegation(), "delegated");
    assert!(!s.state.asks[&plan_ask].given, "off to delegated gives nothing");
    assert!(given_events(&delegated).is_empty());

    let reached = set_level(&mut s, json!({"self-sustained": true}));
    assert_eq!(s.stage(CARD), Stage::Brief, "reaching self-sustained must not approve a waiting outline");
    assert!(s.state.asks[&plan_ask].given);
    let givens = given_events(&reached);
    assert_eq!(givens.len(), 1);
    let line = |s: &Sim| wakes::line(&s.state, &givens[0].what);
    assert_eq!(line(&s).as_deref(), Some(format!("ask given to you (self-sustained): {plan_ask}").as_str()));

    // An ask already given stays given below self-sustained, its line without a level, and is not given again.
    for lower in [json!({}), json!({"off": true})] {
        assert!(given_events(&set_level(&mut s, lower)).is_empty());
        assert!(s.state.asks[&plan_ask].given, "a lower level leaves already-given asks with the orchestrator");
        assert_eq!(line(&s).as_deref(), Some(format!("ask given to you: {plan_ask}").as_str()));
        let again = set_level(&mut s, json!({"self-sustained": true}));
        assert!(given_events(&again).is_empty(), "no second given line follows");
    }
}

#[test]
fn visual_off_on_self_sustained_waiting_plan_gives_plan_without_mock_link() {
    for given in [false, true] {
        let mut s = Sim::new();
        s.config.mork.vite = Some("vite".into());
        start_brief(&mut s, CARD, json!({"self-sustained": given, "visual": true}));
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
        assert_eq!(next.given, given);
        assert!(!next.text.contains("mock:"), "re-offered outline ask must drop the mock link: {}", next.text);
        assert_eq!(notifies(&d, next.id.as_str()), !given);
        assert_eq!(given_events(&d).len(), usize::from(given));
        let current = next.id.clone();
        assert_ne!(stale, current);
        assert!(s.operator(json!({"approve": {"card": CARD, "ask": stale}})).is_err());
        s.operator(json!({"approve": {"card": CARD, "ask": current}})).unwrap();
    }
}

#[test]
fn blocked_and_engine_asks_are_not_auto_given() {
    let mut s = Sim::new();
    start_brief(&mut s, CARD, json!({"self-sustained": true}));
    let mut blocked = reply("blocked", "Need credentials");
    blocked["hand"]["message"] = json!("Please add the staging key");
    blocked["hand"]["ask"] = json!(true);
    let d = s.turn(&format!("{CARD}/builder"), blocked);
    let ask = open_ask(&s, AskKind::Blocked);
    assert!(!ask.given, "blocked asks must never be auto-given");
    assert!(notifies(&d, ask.id.as_str()));
    assert!(given_events(&d).is_empty());

    // Its actionable engine ask stays the operator's at every level; only a self-sustained card asks for help with it.
    for (extra, helped) in [(json!({"delegated": true}), false), (json!({"self-sustained": true}), true)] {
        let mut s = Sim::new();
        start_brief(&mut s, CARD, extra.clone());
        let id = s.turn_started(&format!("{CARD}/builder"));
        let d = s.apply(Event::JobEnded { id, end: JobEnd::Failed { words: "boom".into() } });
        let err = open_ask(&s, AskKind::Error);
        assert!(!err.given, "{extra}: engine asks must never be auto-given");
        assert!(notifies(&d, err.id.as_str()));
        assert!(given_events(&d).is_empty());
        let asked = s.engine_to(CARD, "orchestrator").iter().any(|m| m.headline == "Handle an engine ask");
        assert_eq!(asked, helped, "{extra}");
    }
}

// why: test helper: setup commands must succeed.
#[allow(clippy::unwrap_used)]
fn to_round_failed(s: &mut Sim, extra: serde_json::Value, findings: &[serde_json::Value]) {
    start_brief(s, CARD, extra);
    offer_outline(s, CARD);
    if s.card(CARD).gives_asks() {
        s.cmd(Sender::Orchestrator("web".into()), json!({"approve": {"card": CARD}})).unwrap();
    } else {
        s.operator(json!({"approve": {"card": CARD}})).unwrap();
    }
    offer_plan(s, CARD);
    s.settle_actions();
    s.built(CARD, "h1", "base1");
    s.checks(CARD, 0, &[]);
    s.candidate(CARD);
    s.round_asked(CARD);
    s.round_ends(CARD, &[], findings);
    s.proofs_copied();
}

#[test]
fn failed_review_round_routes_by_delegation_level() {
    let finding = json!({"file": "src/a.rs", "line": 3, "summary": "src/a.rs is wrong", "proof": "a proof"});
    for extra in [json!({}), json!({"delegated": true}), json!({"self-sustained": true})] {
        let mut s = Sim::new();
        to_round_failed(&mut s, extra.clone(), std::slice::from_ref(&finding));
        let d = s.suite(CARD, 0);
        if s.card(CARD).delegated {
            assert!(s.card(CARD).triage.is_none(), "{extra}: delegated card must not open triage");
            assert!(!s.state.asks.values().any(|a| a.open && a.kind == AskKind::Triage));
            assert!(given_events(&d).is_empty(), "{extra}: delegated failed round must not wake orchestrator");
            s.imported(CARD);
            let req = s.engine_to(CARD, "builder").into_iter().rfind(|m| m.kind == MessageKind::Request).unwrap();
            assert!(
                req.text.contains("1. (#1) [yours to decide] src/a.rs:3: src/a.rs is wrong"),
                "{extra}: {}",
                req.text
            );
            assert!(!req.text.contains("Triaged by"), "{extra}: {}", req.text);
            let rc = s.review_card(CARD);
            s.cmd(
                Sender::Agent(format!("{CARD}/builder").into()),
                json!({"resolve": {"card": rc, "n": 1, "declined": true}}),
            )
            .unwrap();
        } else {
            let ask = open_ask(&s, AskKind::Triage);
            assert!(!ask.given, "{extra}: non-delegated triage ask must stay the operator's");
            assert!(
                ask.notice && notifies(&d, ask.id.as_str()),
                "{extra}: non-delegated triage must notify the operator"
            );
            assert!(
                s.cmd(Sender::Orchestrator("web".into()), json!({"triage": {"card": CARD, "fix": ["1"]}})).is_err(),
                "{extra}: ungiven orchestrator must be refused"
            );
            s.operator(json!({"triage": {"card": CARD, "fix": ["1"]}})).unwrap();
            s.imported(CARD);
            let req = s.engine_to(CARD, "builder").into_iter().rfind(|m| m.kind == MessageKind::Request).unwrap();
            assert!(req.text.contains("[fix]"), "{extra}: {}", req.text);
        }
    }
}

#[test]
fn delegated_failed_round_and_suite_failure_combine_into_one_builder_request() {
    let finding = json!({"file": "src/a.rs", "line": 3, "summary": "Broken check", "proof": "a proof"});
    let mut s = Sim::new();
    to_round_failed(&mut s, json!({"delegated": true}), std::slice::from_ref(&finding));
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
fn turning_delegation_on_releases_ungiven_triage_and_keeps_given_triage() {
    let finding = json!({"file": "src/a.rs", "line": 3, "summary": "Needs decision", "proof": "a proof"});
    for cmd in [json!({"delegate": {"card": CARD}}), json!({"delegate": {"card": CARD, "self-sustained": true}})] {
        let mut s = Sim::new();
        to_round_failed(&mut s, json!({}), std::slice::from_ref(&finding));
        s.suite(CARD, 1);
        let ask_id = open_ask(&s, AskKind::Triage).id.clone();

        let d = s.apply(Event::Command { from: Sender::Operator, cmd: serde_json::from_value(cmd.clone()).unwrap() });
        assert!(d.answer.as_ref().is_some_and(Result::is_ok));
        assert!(!s.state.asks[&ask_id].open, "{cmd}: ungiven triage ask must close on delegate on");
        assert!(s.card(CARD).triage.is_none());
        assert!(given_events(&d).is_empty(), "{cmd}: must not give triage ask to orchestrator");
        s.imported(CARD);
        let req = s.engine_to(CARD, "builder").into_iter().rfind(|m| m.kind == MessageKind::Request).unwrap();
        assert!(req.text.contains("1. (#1) [yours to decide] src/a.rs:3: Needs decision"), "{}", req.text);
        assert!(req.text.contains("The suite failed (exit 1)"), "{}", req.text);
    }

    let mut s = Sim::new();
    to_round_failed(&mut s, json!({}), std::slice::from_ref(&finding));
    s.suite(CARD, 0);
    let ask_id = open_ask(&s, AskKind::Triage).id.clone();
    s.operator(json!({"give": {"ask": ask_id.as_str()}})).unwrap();
    let d = s.apply(Event::Command {
        from: Sender::Operator,
        cmd: serde_json::from_value(json!({"delegate": {"card": CARD}})).unwrap(),
    });
    assert!(s.state.asks[&ask_id].open && s.state.asks[&ask_id].given, "already-given triage stays given");
    assert!(s.card(CARD).triage.is_some());
    assert!(given_events(&d).is_empty());
    s.cmd(Sender::Orchestrator("web".into()), json!({"triage": {"card": CARD, "fix": ["1"]}})).unwrap();
    assert!(s.card(CARD).triage.is_none());
}

#[test]
fn delegation_toggle_while_failed_round_waits_for_suite_uses_current_level() {
    let finding = json!({"file": "src/a.rs", "line": 3, "summary": "Late toggle", "proof": "a proof"});
    let mut s = Sim::new();
    to_round_failed(&mut s, json!({}), std::slice::from_ref(&finding));
    s.operator(json!({"delegate": {"card": CARD}})).unwrap();
    let d = s.suite(CARD, 0);
    assert!(s.card(CARD).triage.is_none());
    assert!(given_events(&d).is_empty());
    s.imported(CARD);
    let req = s.engine_to(CARD, "builder").into_iter().rfind(|m| m.kind == MessageKind::Request).unwrap();
    assert!(req.text.contains("[yours to decide]"), "{}", req.text);

    let mut off = Sim::new();
    to_round_failed(&mut off, json!({"delegated": true}), std::slice::from_ref(&finding));
    off.operator(json!({"delegate": {"card": CARD, "off": true}})).unwrap();
    let d = off.suite(CARD, 0);
    let ask = open_ask(&off, AskKind::Triage);
    assert!(!ask.given && ask.notice && notifies(&d, ask.id.as_str()));
}

#[test]
fn paused_all_resolved_triage_restarts_gates_on_resume_and_direct_non_verification_dispatches() {
    let finding = json!({"file": "src/a.rs", "line": 3, "summary": "Single nit", "proof": "a proof"});
    let mut s = Sim::new();
    to_round_failed(&mut s, json!({}), std::slice::from_ref(&finding));
    s.suite(CARD, 0);
    let rc = s.review_card(CARD);
    s.operator(json!({"stop": {"card": CARD}})).unwrap();
    s.operator(json!({"resolve": {"card": rc, "n": 1, "declined": true}})).unwrap();
    s.operator(json!({"delegate": {"card": CARD}})).unwrap();
    assert!(s.card(CARD).triage.is_none());
    assert_eq!(s.card(CARD).gates.checks_waiting, s.card(CARD).head);
    assert_eq!(s.stage(CARD), Stage::Build, "paused card must not start checks until resume");
    s.operator(json!({"resume": {"card": CARD}})).unwrap();
    assert_eq!(s.stage(CARD), Stage::Checks, "resume must restart checks after paused all-resolved release");

    let mut d = Sim::new();
    start_brief(&mut d, CARD, json!({"self-sustained": true}));
    offer_outline(&mut d, CARD);
    d.cmd(Sender::Orchestrator("web".into()), json!({"approve": {"card": CARD}})).unwrap();
    offer_plan(&mut d, CARD);
    d.settle_actions();
    d.built(CARD, "h1", "base1");
    d.checks(CARD, 0, &[]);
    d.candidate(CARD);
    d.round_asked(CARD);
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
fn planning_with_visual_off(self_sustained: bool, rebrief: bool) -> Sim {
    let mut s = Sim::new();
    s.config.mork.vite = Some("vite".into());
    start_brief(&mut s, CARD, json!({"self-sustained": self_sustained, "visual": true}));
    let builder = Sender::Agent(format!("{CARD}/builder").into());
    s.cmd(
        builder.clone(),
        json!({"deliverables": {"card": CARD, "names": ["First | First screen", "Next | Next screen"]}}),
    )
    .unwrap();
    offer_plan(&mut s, CARD);
    s.operator(json!({"approve": {"card": CARD}})).unwrap();
    s.operator(json!({"visual": {"card": CARD, "off": true}})).unwrap();
    if rebrief {
        s.operator(json!({"brief": {"card": CARD}})).unwrap();
        s.cmd(builder, json!({"deliverables": {"card": CARD, "names": ["Next | Next screen"]}})).unwrap();
    } else {
        finish_first(&mut s);
    }
    assert_eq!(s.card(CARD).mock.unwrap().step, mork_types::card::MockStep::Approved);
    s
}

// The first deliverable's `built` hands the next its difficulty and handoff; its capture rolls the card back to brief.
fn finish_first(s: &mut Sim) {
    let mut done = reply("built", "First screen built");
    done["review"] = Value::Null;
    done["next_difficulty"] = json!("reasoning=3.5");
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
    for (self_sustained, rebrief) in [(true, false), (false, false), (true, true), (false, true)] {
        let mut s = planning_with_visual_off(self_sustained, rebrief);
        let port = s.card(CARD).mock.unwrap().port.unwrap();
        let link = format!("http://{CARD}.localhost:{port}/");
        let stale = if rebrief {
            offer_outline(&mut s, CARD);
            let old = open_ask(&s, AskKind::ApproveBrief);
            assert_eq!(old.given, self_sustained);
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
    let mut s = planning_with_visual_off(false, false);
    let old = s.turn_started(&format!("{CARD}/builder"));
    s.operator(json!({"visual": {"card": CARD}})).unwrap();
    s.draw(CARD, "The plan.");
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
    start_brief(&mut s, CARD, json!({"self-sustained": true}));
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
    s.operator(json!({"give": {"ask": blocked_id.as_str()}})).unwrap();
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
    start_brief(&mut s, CARD, json!({"self-sustained": true}));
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
        let err = s.cmd(sender.clone(), json!({"say": {"place": CARD, "text": "Pick 1", "choice": 1}})).unwrap_err();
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

    s.cmd(Sender::Orchestrator("web".into()), json!({"say": {"place": CARD, "text": "Keep it", "choice": 1}})).unwrap();
    assert!(!s.state.asks[&answer_id].open, "own project's orchestrator closes the given answer ask");
    let last = s.messages(CARD).pop().unwrap();
    assert_eq!(last.delegated.as_ref(), Some(&answer_id));
}

#[test]
fn the_brief_prompt_spars_at_off_and_is_led_in_exact_names_at_delegated_and_self_sustained() {
    let spar = "Delegation is off: before any recap, spar the design with the operator";
    let (outline, plan) =
        ("settle the card's rough outline and plan no deliverable", "settle the current deliverable’s questions");
    let names = "by their exact names in every ask and answer";
    // Phrases no manual or role text holds, since a startup prompt carries those whole.
    let (forks, no_fork) = ("one flagged hand per layer that holds a real fork", "gets no ask and no decision note");
    let proposes = "Say of a solution detail in the card that the card proposes it";
    // The led brief's threshold and default updates, and the first request's rule they replace.
    let (leads, told) = ("At this level you lead the design.", "never word it as options, never end a turn for it");
    let (in_recap, whole) = ("Put in-scope defaults that follow established practice", "the outline in its `message`");
    // Spec's scope rule, in words the manual's and the role's copies of it don't hold.
    let scope = "never asking again only because it goes beyond the card's original wording";
    let builder = format!("{CARD}/builder");
    for (extra, carries) in [
        (json!({}), [true, false, false]),
        (json!({"delegated": true}), [false, true, true]),
        (json!({"self-sustained": true}), [false, true, true]),
    ] {
        let mut s = Sim::new();
        start_brief(&mut s, CARD, extra.clone());
        // In Spec the brief asks for the outline, its walk ending with the split and naming no current deliverable.
        let (_, _, prompt) = s.turn_planned(&builder, &["x"]);
        assert_eq!([spar, outline, names].map(|text| prompt.contains(text)), carries, "{extra}: {prompt}");
        let rules = [carries[0], carries[0], carries[2]];
        assert_eq!([forks, no_fork, proposes].map(|text| prompt.contains(text)), rules, "{extra}: {prompt}");
        // Its first request and its standing section both carry the led brief's rules, Off neither.
        let led = [carries[2], carries[2], carries[0], carries[0]];
        assert_eq!([leads, told, in_recap, whole].map(|text| prompt.contains(text)), led, "{extra}: {prompt}");
        assert_eq!(prompt.matches(leads).count(), if carries[2] { 2 } else { 0 }, "{extra}: {prompt}");
        // The first request and the standing section both carry Spec's scope rule, at every level.
        assert_eq!(prompt.matches(scope).count(), 2, "{extra}: {prompt}");
        assert_eq!(prompt.contains("then, sparred the same way, the deliverable split"), carries[0], "{prompt}");
        assert_eq!(prompt.contains("leaving exact names and proof to the deliverables"), carries[0], "{prompt}");
        assert!(!prompt.contains("proof and verification"), "{prompt}");
        assert!(!prompt.contains(plan) && !prompt.contains("Current deliverable"), "{prompt}");
        // Once the outline is approved a fresh session plans the deliverable, omitting test-verification sparring.
        s.outline_approved(CARD);
        let (_, _, prompt) = s.turn_planned(&builder, &["x"]);
        assert_eq!([spar, plan, names].map(|text| prompt.contains(text)), carries, "{extra}: {prompt}");
        assert_eq!([forks, no_fork, proposes].map(|text| prompt.contains(text)), rules, "{extra}: {prompt}");
        assert_eq!([leads, told].map(|text| prompt.contains(text)), [carries[2]; 2], "{extra}: {prompt}");
        assert!(!prompt.contains(scope), "{extra}: {prompt}");
        assert!(!prompt.contains("its verification and production validation"), "{prompt}");
        let no_tests = "Do not spar test verification or ask the operator what tests to write";
        let prod_val = "Spar production validation after the layers, the same way with a flagged hand, only when this deliverable introduces a production outcome check, rollout verification, or monitoring surface.";
        assert_eq!(prompt.contains(no_tests), carries[0], "{prompt}");
        assert_eq!(prompt.contains(prod_val), carries[0], "{prompt}");
        assert!(prompt.contains("## The outline's handoff\n\nRead src first."), "{prompt}");
        assert!(prompt.contains("Current deliverable: Implementation.") && !prompt.contains(outline), "{prompt}");
    }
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

const HAND_ONLY: &str = "an agent reaches the operator only by raising its hand";

// fac-979: the builder that leads a design tells the operator each default it settles, in its room, waking nobody.
#[test]
fn a_led_briefs_room_builder_tells_the_operator_a_default_without_an_ask_or_a_wake() {
    let builder = format!("{CARD}/builder");
    for extra in [json!({"delegated": true}), json!({"self-sustained": true})] {
        let mut s = Sim::new();
        start_brief(&mut s, CARD, extra.clone());
        s.turn(&builder, reply("working", "Scouting"));
        let asks = s.state.asks.len();
        let d = tell(&mut s, &builder, CARD, "operator", "update");
        let seq = d.answer.clone().and_then(Result::ok).map(|a| a["say"].clone());
        let told = s.messages(CARD).pop().unwrap_or_else(|| panic!("{extra}: nothing posted"));
        assert_eq!(seq, Some(json!({"seq": told.seq, "to": "operator"})), "{extra}");
        assert_eq!(
            (told.from.label(), told.to.as_deref(), told.kind),
            (builder.clone(), Some("operator"), MessageKind::Update)
        );
        assert!(told.text.starts_with("One totals table"), "{extra}: {told:?}");
        assert_eq!(s.state.asks.len(), asks, "{extra}: an update raises no ask");
        assert!(d.intents.iter().all(|i| !matches!(i, Intent::Notify { .. })), "{extra}: {:?}", d.intents);
        assert!(!s.owed(&builder), "{extra}: its own update wakes nobody");
        // His other names, and a kind that wants an answer, stay a raised hand's.
        for (to, kind) in [("room", "update"), ("runner", "update"), ("mork", "update"), ("operator", "request")] {
            assert!(refusal(&tell(&mut s, &builder, CARD, to, kind)).contains(HAND_ONLY), "{extra}: {to} {kind}");
        }
        // Its DM seat and its researcher are no room builder.
        s.operator(json!({"dm": {"card": CARD, "role": "builder"}})).unwrap();
        let dm = format!("{CARD}/builder/dm");
        for place in [CARD, dm.as_str()] {
            assert!(refusal(&tell(&mut s, &dm, place, "operator", "update")).contains(HAND_ONLY), "{extra}: {place}");
        }
        let spawn =
            json!({"spawn": {"card": CARD, "role": "researcher", "task": "Read it.", "difficulty": "code=3.0"}});
        let child = s.cmd(Sender::Agent(builder.as_str().into()), spawn).unwrap()["spawn"]["agent"].clone();
        let child = child.as_str().unwrap().to_owned();
        let place = s.state.agents[child.as_str()].place.to_string();
        let said = refusal(&tell(&mut s, &child, &place, "operator", "update"));
        assert!(said.contains("you never reach the operator"), "{extra}: {said}");
        // Past the brief the route is closed again.
        let mut s = Sim::new();
        start_brief(&mut s, CARD, extra.clone());
        offer_plan(&mut s, CARD);
        s.settle_actions();
        assert_eq!(s.stage(CARD), Stage::Build);
        assert!(refusal(&tell(&mut s, &builder, CARD, "operator", "update")).contains(HAND_ONLY), "{extra}: at build");
    }
    // With delegation off, and for a report card's foreman at any level, the operator is reached by a hand alone.
    let mut s = Sim::new();
    start_brief(&mut s, CARD, json!({}));
    assert!(refusal(&tell(&mut s, &builder, CARD, "operator", "update")).contains(HAND_ONLY));
    start_card(&mut s, "web-2", json!({"mode": "report", "delegated": true}));
    assert_eq!(s.stage("web-2"), Stage::Report);
    assert!(refusal(&tell(&mut s, "web-2/foreman", "web-2", "operator", "update")).contains(HAND_ONLY));
}

// why: test helper: a missing expected message is a test failure.
#[allow(clippy::unwrap_used)]
fn last(s: &Sim, place: &str, pick: impl Fn(&mork_types::state::Message) -> bool) -> mork_types::state::Message {
    s.messages(place).into_iter().rfind(|m| pick(m)).unwrap()
}

// fac-979: where the builder leads the design the room repeats no outline, sketch or approved plan; Off shows each.
#[test]
fn a_led_cards_room_folds_its_outline_and_repeats_no_sketch_or_approved_plan() {
    let builder = format!("{CARD}/builder");
    for (extra, led) in
        [(json!({}), false), (json!({"delegated": true}), true), (json!({"self-sustained": true}), true)]
    {
        let mut s = Sim::new();
        start_brief(&mut s, CARD, extra.clone());
        let cut = json!({"deliverables": {"card": CARD, "names": ["Implementation | Implement the change"]}});
        let outline = |m: &mork_types::state::Message| m.text.starts_with("deliverables: 1");
        // His own cut is his message in the room at every level; only the builder's is addressed to it, which folds it.
        s.operator(cut.clone()).unwrap();
        assert_eq!(last(&s, CARD, outline).to, None, "{extra}");
        s.cmd(Sender::Agent(builder.as_str().into()), cut).unwrap();
        assert_eq!(last(&s, CARD, outline).to.as_deref(), led.then_some("builder"), "{extra}");

        let mut recap = common::outline_recap();
        recap["hand"]["changes"] = json!(["The page shows each month's total."]);
        s.turn(&builder, recap);
        let sketch = "What changes\n- The page shows each month's total.";
        let hand = last(&s, CARD, |m| m.kind == MessageKind::Hand);
        let text = if led {
            "The outline: one deliverable.".to_owned()
        } else {
            format!("{sketch}\n\nThe outline: one deliverable.")
        };
        assert_eq!(hand.text, text, "{extra}");
        assert!(hand.hand.is_some_and(|h| h.sketch().is_some()), "{extra}: the hand keeps its sketch");
        assert!(s.card(CARD).draft.is_some_and(|d| d.starts_with(sketch)), "{extra}: the card keeps the sketch");

        s.operator(json!({"approve": {"card": CARD}})).unwrap();
        s.settle_actions();
        offer_plan(&mut s, CARD);
        s.settle_actions();
        assert_eq!(s.stage(CARD), Stage::Build, "{extra}");
        let approved = last(&s, CARD, |m| m.headline == format!("{CARD}'s deliverable plan is approved"));
        let lead = format!("the operator approved Implementation on {CARD}.");
        if led {
            assert_eq!(approved.text, lead, "{extra}");
        } else {
            let plan = format!("{lead} The approved deliverable plan follows:\n\n");
            assert!(
                approved.text.starts_with(&plan) && approved.text.contains("The plan."),
                "{extra}: {}",
                approved.text
            );
        }
    }
}

// A writable turn's capture settled with no new head, which the builder's next turn waits for.
fn captured(s: &mut Sim) {
    for id in s.open_jobs(|p| matches!(p, Purpose::Bundle { .. })) {
        s.end_job(&id, json!({"branch": CARD, "head": null, "clean": true, "dirty": [], "bundle": false}));
    }
    s.settle_actions();
}

// The prompt of the builder's resumed turn: its due turn asks a question, and the operator's answer brings the next.
// why: test helper: a refused answer is a test failure.
#[allow(clippy::unwrap_used)]
fn resumed_prompt(s: &mut Sim) -> String {
    let builder = format!("{CARD}/builder");
    let mut question = reply("working", "Question");
    question["hand"]["message"] = json!("Which table holds it?");
    question["hand"]["ask"] = json!(true);
    s.turn(&builder, question);
    captured(s);
    s.operator(json!({"say": {"place": CARD, "text": "The cards table."}})).unwrap();
    s.turn_planned(&builder, &["x"]).2
}

#[test]
fn only_a_sparring_builders_resumed_reminder_ends_with_the_layer_ask_exception() {
    use mork_core::maintenance::manuals::{ASK_REMINDER, SPARRING_REMINDER};
    for (extra, spars) in
        [(json!({}), true), (json!({"delegated": true}), false), (json!({"self-sustained": true}), false)]
    {
        let mut s = Sim::new();
        start_brief(&mut s, CARD, extra.clone());
        let prompt = resumed_prompt(&mut s);
        let (_, after) =
            prompt.rsplit_once(ASK_REMINDER).unwrap_or_else(|| panic!("{extra}: no ask reminder: {prompt}"));
        let exception = format!(" {SPARRING_REMINDER} Your outcomes: ");
        assert_eq!(after.starts_with(&exception), spars, "{extra}: {after}");
        assert_eq!(prompt.contains(SPARRING_REMINDER), spars, "{extra}: {prompt}");
        assert!(!after.trim_end().contains('\n'), "{extra}: the reminder ends the prompt: {after}");
    }

    // Once its plan is approved an Off card's builder no longer spars: its resumed reminder drops the exception.
    let mut s = Sim::new();
    start_brief(&mut s, CARD, json!({}));
    offer_plan(&mut s, CARD);
    s.settle_actions();
    assert_eq!(s.stage(CARD), Stage::Build);
    let prompt = resumed_prompt(&mut s);
    assert!(prompt.contains(ASK_REMINDER) && !prompt.contains(SPARRING_REMINDER), "{prompt}");
}

// Ends the card's run with no work, so its next start reads it as the prior run.
// why: test helper: a refused close is a test failure.
#[allow(clippy::unwrap_used)]
fn close_run(s: &mut Sim) {
    s.operator(json!({"close": {"card": CARD, "why": "Start again"}})).unwrap();
    captured(s);
}

#[test]
fn project_auto_starts_self_sustained_and_a_named_level_overrides_it_and_the_prior_run() {
    for (named, level) in [
        (json!({}), "self-sustained"),
        (json!({"off": true}), "off"),
        (json!({"delegated": true}), "delegated"),
        (json!({"self-sustained": true}), "self-sustained"),
    ] {
        let mut auto = Sim::new();
        auto.operator(json!({"auto": {"project": "web"}})).unwrap();
        start_brief(&mut auto, CARD, named.clone());
        assert_eq!(auto.card(CARD).delegation(), level, "{named}: over project auto");

        let mut again = Sim::new();
        start_brief(&mut again, CARD, json!({"self-sustained": true}));
        close_run(&mut again);
        start_brief(&mut again, CARD, named.clone());
        assert_eq!((again.card(CARD).run, again.card(CARD).delegation()), (2, level), "{named}: over the prior run");
    }

    let mut off = Sim::new();
    start_brief(&mut off, CARD, json!({}));
    assert_eq!(off.card(CARD).delegation(), "off", "with no auto, prior run or named level a card starts off");
}

#[test]
fn a_start_naming_two_levels_is_refused() {
    for pair in [["off", "delegated"], ["off", "self-sustained"], ["delegated", "self-sustained"]] {
        let mut s = Sim::new();
        s.board(CARD, "web");
        let mut start = json!({"card": CARD, "difficulty": "3.5"});
        for flag in pair {
            start[flag] = json!(true);
        }
        let err = s.operator(json!({"start": start})).unwrap_err();
        assert_eq!(err.code, ErrorCode::Refused, "{pair:?}");
        assert_eq!(err.message, "choose one of --off, --delegated or --self-sustained");
        assert!(!s.state.cards.contains_key(CARD), "{pair:?}: a refused start makes no card");
    }
}

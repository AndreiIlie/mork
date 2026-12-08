// fac-945: a plat card's draft is checked before its approve ask and stamped at approve, each built head is verified,
// and its plan is applied in its candidate (an in-repo map) or after it lands (a plat store); others are as before.

// why: test code: a failed unwrap is the test failing.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::{Sim, reply, sha};
use mork_core::decide::buzz::buzz;
use mork_core::decide::{Event, JobEnd, SessionSeen};
use mork_core::views::{outside::Outside, place::place, screen::screen};
use mork_types::action::ActionWhat;
use mork_types::ask::{AskKind, Color};
use mork_types::card::Stage;
use mork_types::protocol::ErrorCode;
use mork_types::state::Sender;
use mork_types::work::{CheckRun, Checkout, FinalRun, Made, PrSeen, PrState, Purpose};
use mork_types::{CardId, Command, JobId, Sha};
use serde_json::{Value, json};

const CARD: &str = "web-1";
const BUILDER: &str = "web-1/builder";

// A card of `web` at brief, its clone's end saying whether its starting commit holds a plat map.
fn started(s: &mut Sim, plat: bool) {
    s.board(CARD, "web");
    s.operator(json!({"start": {"card": CARD, "difficulty": "3.5"}})).unwrap();
    s.settle_actions();
    let id = s.open_jobs(|p| matches!(p, Purpose::Clone { card: c, .. } if c.as_str() == CARD))[0].clone();
    s.end_job(&id, json!({"plat": plat}));
    s.settle_actions();
    assert_eq!(s.stage(CARD), Stage::Brief);
}

fn recap(s: &mut Sim) {
    let mut r = reply("brief-ready", "The plan");
    r["hand"]["message"] = json!("- where: src\n---\nThe plan.");
    s.recap(CARD, r);
}

fn approve_asks(s: &Sim) -> usize {
    let of_card = |a: &&mork_types::ask::Ask| a.card.as_ref().is_some_and(|c| c.as_str() == CARD);
    s.state.asks.values().filter(|a| a.open && a.kind == AskKind::ApproveBrief).filter(of_card).count()
}

fn red_errors(s: &Sim) -> Vec<String> {
    let red = |a: &&mork_types::ask::Ask| a.open && a.kind == AskKind::Error && a.color == Color::Red;
    s.state.asks.values().filter(red).map(|a| a.text.clone()).collect()
}

fn checks(s: &mut Sim) -> Vec<JobId> {
    s.open_jobs(|p| matches!(p, Purpose::PlatCheck { card, deliverable: 1 } if card.as_str() == CARD))
}

fn stamps(s: &mut Sim) -> Vec<JobId> {
    s.open_jobs(|p| matches!(p, Purpose::PlatApprove { card, deliverable: 1 } if card.as_str() == CARD))
}

fn fail(s: &mut Sim, id: &JobId, words: &str) {
    s.apply(Event::JobRunning { id: id.clone() });
    s.apply(Event::JobEnded { id: id.clone(), end: JobEnd::Failed { words: words.into() } });
}

// The plat card's recap offered and approved, its stamp owed.
fn approved(s: &mut Sim) {
    started(s, true);
    recap(s);
    let id = checks(s)[0].clone();
    s.end_job(&id, json!({"problems": []}));
    s.operator(json!({"approve": {"card": CARD}})).unwrap();
    assert_eq!(s.stage(CARD), Stage::Build);
}

#[test]
fn a_plat_recap_is_offered_once_its_draft_checks_clean() {
    let mut s = Sim::new();
    started(&mut s, true);
    assert!(s.card(CARD).plat);
    let brief = s.engine_to(CARD, "builder").pop().unwrap();
    assert!(brief.text.contains("plat check --draft \"$MORK_PLAT_DRAFT\""), "{}", brief.text);
    assert!(brief.text.contains("a deliverable that changes no box carries `\"changes\": []`"), "{}", brief.text);
    recap(&mut s);
    assert_eq!(approve_asks(&s), 0, "a plat recap waits for its draft's check");
    assert!(!s.card(CARD).recap);
    let ids = checks(&mut s);
    assert_eq!(ids.len(), 1, "jobs {:?}", s.pending_jobs());
    s.end_job(&ids[0], json!({"problems": []}));
    assert_eq!(approve_asks(&s), 1);
    assert!(s.card(CARD).recap);
}

#[test]
fn a_pending_visual_plat_recap_shows_the_mock_after_a_port_collision() {
    let old = "http://web-1.localhost:41001/";
    let new = "http://web-1.localhost:41002/";
    for (last_port, expected) in [(41002, Some(new)), (41001, None)] {
        let mut s = Sim::new();
        s.config.mork.vite = Some("vite".into());
        s.config.mork.port_range = format!("41000-{last_port}");
        started(&mut s, true);
        s.operator(json!({"visual": {"card": CARD}})).unwrap();
        let mut r = reply("brief-ready", "The plan");
        r["hand"]["message"] = json!("The plan.");
        if expected.is_some() {
            r["hand"]["message"] = json!(format!("The plan's mock is at {old}"));
            r["hand"]["changes"] = json!([format!("See {old}")]);
            r["hand"]["code_shape"] = json!([format!("Render {old}")]);
        }
        s.recap(CARD, r);
        let check = checks(&mut s)[0].clone();
        assert_eq!(approve_asks(&s), 0);
        let history = s.state.messages.clone();

        s.apply(Event::MockPortCollision { card: CARD.into(), port: 41001 });
        assert_eq!(approve_asks(&s), 0);
        s.end_job(&check, json!({"problems": []}));
        assert_eq!(approve_asks(&s), 1);
        let screen = screen(&s.state, &Outside::default(), s.ctx());
        let brief = screen.hands.iter().find_map(|h| h.brief.as_ref()).unwrap();
        assert_eq!(brief.mock.as_deref(), expected);
        let detail = brief.detail.as_deref().unwrap();
        if let Some(new) = expected {
            assert_eq!(brief.changes, [format!("See {new}")]);
            assert_eq!(brief.code_shape, [format!("Render {new}")]);
            assert_eq!(detail, format!("The plan's mock is at {new}"));
        } else {
            assert!(detail.contains("No port in the configured range is available."), "{detail}");
        }
        assert!(s.state.messages.starts_with(&history));
    }
}

#[test]
fn a_draft_with_problems_withdraws_the_recap_and_asks_for_a_fix() {
    let mut s = Sim::new();
    started(&mut s, true);
    recap(&mut s);
    let missing = "no draft plan at /f/work/web-1/plat/web-1.json";
    let id = checks(&mut s)[0].clone();
    s.end_job(&id, json!({"problems": [missing, "box \"a\" is added twice"]}));
    let c = s.card(CARD);
    assert!(c.draft.is_none() && !c.recap);
    assert_eq!(approve_asks(&s), 0);
    let asked = s.engine_to(CARD, "builder").pop().unwrap();
    assert!(asked.text.contains(missing) && asked.text.contains("box \"a\" is added twice"), "{}", asked.text);
    assert!(s.owed(BUILDER));
    assert!(red_errors(&s).is_empty(), "a draft's problems are the builder's to fix: {:?}", red_errors(&s));
}

#[test]
fn a_recap_withdrawn_while_its_draft_is_checked_is_not_offered() {
    let mut s = Sim::new();
    started(&mut s, true);
    recap(&mut s);
    s.operator(json!({"say": {"place": CARD, "text": "Hold on."}})).unwrap();
    assert!(s.card(CARD).draft.is_none());
    let id = checks(&mut s)[0].clone();
    s.end_job(&id, json!({"problems": []}));
    assert_eq!(approve_asks(&s), 0);
    assert!(!s.card(CARD).recap);
}

#[test]
fn a_failed_check_raises_a_red_ask_that_resume_runs_again() {
    let mut s = Sim::new();
    started(&mut s, true);
    recap(&mut s);
    let id = checks(&mut s)[0].clone();
    fail(&mut s, &id, "plat: no plat map here: run plat init");
    assert_eq!(red_errors(&s).len(), 1, "{:?}", red_errors(&s));
    assert_eq!(approve_asks(&s), 0);
    s.operator(json!({"resume": {"card": CARD}})).unwrap();
    assert!(red_errors(&s).is_empty());
    let again = checks(&mut s);
    assert_eq!(again.len(), 1, "jobs {:?}", s.pending_jobs());
    s.end_job(&again[0], json!({"problems": []}));
    assert_eq!(approve_asks(&s), 1);
}

#[test]
fn the_approve_stamps_the_draft_before_the_build_turn() {
    let mut s = Sim::new();
    approved(&mut s);
    let header = |s: &Sim| place(&s.state, CARD, Some(0), &Outside::default(), s.ctx()).card.unwrap();
    let pending = header(&s);
    assert!(pending.plat_stamp_pending, "the map still shows the offered draft");
    assert!(!s.owed(BUILDER), "the build turn waits for the owed stamp");
    let ids = stamps(&mut s);
    assert_eq!(ids.len(), 1, "jobs {:?}", s.pending_jobs());
    assert!(!s.owed(BUILDER), "the build turn waits for the running stamp");
    s.end_job(&ids[0], json!({}));
    let ready = header(&s);
    assert!(!ready.plat_stamp_pending, "the open map must refetch the stamped plan");
    assert_eq!((ready.stage, ready.facts), (pending.stage, pending.facts));
    assert!(s.owed(BUILDER));
    let stamped = s.journal.iter().any(|(_, kind, _, data)| kind == "plat.approved" && data["deliverable"] == 1);
    assert!(stamped);
    let build = s.engine_to(CARD, "builder").pop().unwrap();
    assert!(
        build.text.contains("Commit `.plat/plans/web-1.json` exactly as the approve stamped it."),
        "{}",
        build.text
    );
}

#[test]
fn a_failed_stamp_raises_a_red_ask_that_resume_runs_again() {
    let mut s = Sim::new();
    approved(&mut s);
    let id = stamps(&mut s)[0].clone();
    fail(&mut s, &id, "plan \"web-1\" has no D1");
    let red = red_errors(&s);
    assert_eq!(red.len(), 1, "{red:?}");
    assert!(red[0].contains("plat approval stamp"), "{red:?}");
    assert!(!s.owed(BUILDER), "a failed stamp still holds the build turn");
    s.operator(json!({"resume": {"card": CARD}})).unwrap();
    assert!(red_errors(&s).is_empty());
    let again = stamps(&mut s);
    assert_eq!(again.len(), 1, "jobs {:?}", s.pending_jobs());
    s.end_job(&again[0], json!({}));
    assert!(s.owed(BUILDER));
}

#[test]
fn a_card_of_no_plat_map_is_unchanged() {
    let mut s = Sim::new();
    started(&mut s, false);
    assert!(!s.card(CARD).plat);
    assert!(!s.engine_to(CARD, "builder").pop().unwrap().text.contains("MORK_PLAT_DRAFT"));
    recap(&mut s);
    assert_eq!(approve_asks(&s), 1);
    s.operator(json!({"approve": {"card": CARD}})).unwrap();
    assert!(s.owed(BUILDER));
    let plat = |p: &Purpose| matches!(p, Purpose::PlatCheck { .. } | Purpose::PlatApprove { .. });
    assert!(s.open_jobs(plat).is_empty());
    assert!(!s.engine_to(CARD, "builder").pop().unwrap().text.contains(".plat/plans"));
    s.built(CARD, "h1", "base1");
    assert!(verifies(&mut s).is_empty());
    assert_eq!(s.open_jobs(|p| matches!(p, Purpose::Check { .. })).len(), 1);
}

#[test]
fn only_the_operators_window_opens_a_plat_map() {
    let s = Sim::new();
    let map = Command::PlatMap { card: CardId::new(CARD), open: true };
    assert!(buzz(&s.state, &Sender::Operator, &map, s.ctx()).is_none());
    for from in [Sender::Agent(BUILDER.into()), Sender::Orchestrator("web".into()), Sender::Engine, Sender::Pa] {
        assert_eq!(buzz(&s.state, &from, &map, s.ctx()).map(|e| e.code), Some(ErrorCode::Buzz), "{from:?}");
    }
}

// The plat card at build, its outline cut into `names`, its first deliverable's draft checked, approved and stamped.
fn building(s: &mut Sim, names: &[&str]) {
    started(s, true);
    let names: Vec<String> = names.iter().map(|n| format!("{n} | Implement {n}")).collect();
    s.cmd(Sender::Agent(BUILDER.into()), json!({"deliverables": {"card": CARD, "names": names}})).unwrap();
    recap(s);
    let id = checks(s)[0].clone();
    s.end_job(&id, json!({"problems": []}));
    s.operator(json!({"approve": {"card": CARD}})).unwrap();
    let id = stamps(s)[0].clone();
    s.end_job(&id, json!({}));
    assert_eq!(s.stage(CARD), Stage::Build);
}

// The open plat verify jobs, each with the end commits it pins.
fn verifies(s: &mut Sim) -> Vec<(JobId, Vec<Sha>)> {
    let ids = s.open_jobs(|p| matches!(p, Purpose::PlatVerify { card, .. } if card.as_str() == CARD));
    let ends = |s: &Sim, id: &JobId| match s.purpose(id) {
        Purpose::PlatVerify { ends, .. } => ends,
        other => panic!("not plat verify: {other:?}"),
    };
    ids.into_iter().map(|id| (id.clone(), ends(s, &id))).collect()
}

fn finished_deliverable(s: &mut Sim) {
    let mut r = reply("built", "Engine done");
    let (next, handoff) = (json!("reasoning=3.0"), json!("The engine parses input."));
    (r["review"], r["next_difficulty"], r["handoff"]) = (json!(null), next, handoff);
    s.turn(BUILDER, r);
    s.take(CARD, "h1", "base1", &["src/engine.rs"]);
}

fn check_jobs(s: &mut Sim) -> usize {
    s.open_jobs(|p| matches!(p, Purpose::Check { card, .. } if card.as_str() == CARD)).len()
}

const FINDING: &str = "plan \"web-1\" D1: box \"engine\": route \"POST /a\": missing";

#[test]
fn a_finished_deliverable_rolls_over_once_its_head_passes_plat_verify() {
    let mut s = Sim::new();
    building(&mut s, &["Engine", "Window"]);
    finished_deliverable(&mut s);
    let c = s.card(CARD);
    assert_eq!((c.stage, c.plan.unwrap().current), (Stage::Build, 0));
    assert!(c.gates.rollover.is_some() && c.gates.plat_verifying == Some(sha("h1")));
    s.operator(json!({"say": {"place": CARD, "text": "How is it going?"}})).unwrap();
    assert!(!s.owed(BUILDER), "the builder waits for plat verify, which a turn could race into the rollover");
    let verify = verifies(&mut s);
    assert_eq!(verify.len(), 1, "jobs {:?}", s.pending_jobs());
    assert_eq!(verify[0].1, [sha("h1")]);
    assert!(!s.owed(BUILDER), "the builder waits for the running verify");
    s.end_job(&verify[0].0, json!({"findings": []}));
    let c = s.card(CARD);
    assert_eq!((c.stage, c.plan.unwrap().current), (Stage::Brief, 1));
    assert_eq!(c.gates.plat_verifying, None);
    assert_eq!(s.engine_to(CARD, "builder").pop().unwrap().headline, "Plan the next deliverable");
    assert!(s.owed(BUILDER));
}

#[test]
fn a_later_deliverable_pins_the_finished_ones_end_and_is_verified_before_its_checks() {
    // Its head moved, or not: a plat store's stamp commits nothing, and the first head's pass covers no later plan.
    for head in ["h2", "h1"] {
        let mut s = Sim::new();
        store(&mut s);
        building(&mut s, &["Engine", "Window"]);
        finished_deliverable(&mut s);
        let id = verifies(&mut s)[0].0.clone();
        s.end_job(&id, json!({"findings": []}));
        recap(&mut s);
        let id = s.open_jobs(|p| matches!(p, Purpose::PlatCheck { deliverable: 2, .. }))[0].clone();
        s.end_job(&id, json!({"problems": []}));
        s.operator(json!({"approve": {"card": CARD}})).unwrap();
        let id = s.open_jobs(|p| matches!(p, Purpose::PlatApprove { deliverable: 2, .. }))[0].clone();
        s.end_job(&id, json!({}));
        s.built(CARD, head, "base1");
        assert_eq!(s.stage(CARD), Stage::Checks, "{head}");
        assert_eq!(check_jobs(&mut s), 0, "the checks wait for plat verify: {head}");
        let verify = verifies(&mut s);
        assert_eq!(verify.len(), 1, "{head}: jobs {:?}", s.pending_jobs());
        assert_eq!(verify[0].1, [sha("h1"), sha(head)]);
        s.end_job(&verify[0].0, json!({"findings": []}));
        assert_eq!(s.card(CARD).gates.plat_verified, Some(sha(head)));
        assert_eq!(check_jobs(&mut s), 1, "{head}");
    }
}

#[test]
fn hard_findings_before_the_checks_are_a_fix_round() {
    let mut s = Sim::new();
    building(&mut s, &["Engine"]);
    delegated(&mut s);
    s.built(CARD, "h1", "base1");
    let id = verifies(&mut s)[0].0.clone();
    s.end_job(&id, json!({"findings": [FINDING]}));
    let c = s.card(CARD);
    assert_eq!((c.stage, c.revisions), (Stage::Build, 1));
    assert_eq!(c.gates.plat_verified, None);
    assert_eq!(check_jobs(&mut s), 0);
    let asked = s.engine_to(CARD, "builder").pop().unwrap();
    assert_eq!(asked.headline, "Fix plat verify's hard findings below (1)");
    assert!(asked.text.contains(&format!("1. {FINDING}")), "{}", asked.text);
    assert!(s.owed(BUILDER));
}

#[test]
fn hard_findings_before_a_rollover_ask_the_builder_in_its_session() {
    let mut s = Sim::new();
    building(&mut s, &["Engine", "Window"]);
    delegated(&mut s);
    finished_deliverable(&mut s);
    let id = verifies(&mut s)[0].0.clone();
    s.end_job(&id, json!({"findings": [FINDING]}));
    let c = s.card(CARD);
    assert_eq!((c.stage, c.plan.unwrap().current, c.revisions), (Stage::Build, 0, 0));
    assert!(c.gates.rollover.is_none());
    let asked = s.engine_to(CARD, "builder").pop().unwrap();
    assert_eq!(asked.headline, "Fix plat verify's hard findings");
    assert!(asked.text.contains(FINDING), "{}", asked.text);
    assert!(s.state.agents[BUILDER].fix_or_join.is_none(), "no fix round, so no fresh session");
    assert!(s.owed(BUILDER));
}

// Delegation on: hard findings go straight to the builder, as before fac-946.
fn delegated(s: &mut Sim) {
    s.operator(json!({"delegate": {"card": CARD}})).unwrap();
}

fn mismatch_asks(s: &Sim) -> Vec<mork_types::ask::Ask> {
    s.state.asks.values().filter(|a| a.open && a.kind == AskKind::PlatMismatch).cloned().collect()
}

fn amends(s: &mut Sim) -> Vec<JobId> {
    s.open_jobs(|p| matches!(p, Purpose::PlatAmend { card, deliverable: 1 } if card.as_str() == CARD))
}

fn choose(s: &mut Sim, ask: &mork_types::AskId, choice: &str) {
    s.operator(json!({"plat.mismatch": {"card": CARD, "ask": ask, "choice": choice}})).unwrap();
}

// The card's head `h1` built and verified with one hard finding, delegation off: the open mismatch ask.
fn mismatched(s: &mut Sim, rollover: bool) -> mork_types::AskId {
    building(s, if rollover { &["Engine", "Window"] } else { &["Engine"] });
    if rollover {
        finished_deliverable(s);
    } else {
        s.built(CARD, "h1", "base1");
    }
    let before = s.engine_to(CARD, "builder").len();
    let id = verifies(s)[0].0.clone();
    s.end_job(&id, json!({"findings": [FINDING]}));
    let asks = mismatch_asks(s);
    assert_eq!(asks.len(), 1);
    assert_eq!(s.engine_to(CARD, "builder").len(), before, "the builder gets no fix request while the ask waits");
    asks[0].id.clone()
}

#[test]
fn with_delegation_off_hard_findings_wait_on_the_operators_ask() {
    let mut s = Sim::new();
    let ask = mismatched(&mut s, false);
    let c = s.card(CARD);
    assert_eq!((c.stage, c.revisions, c.gates.plat_verified.clone()), (Stage::Build, 0, None));
    assert_eq!(check_jobs(&mut s), 0);
    let held = c.gates.plat_mismatch.clone().unwrap();
    assert_eq!((held.head, held.ask.clone(), held.findings), (sha("h1"), ask.clone(), vec![FINDING.to_owned()]));
    assert_eq!(mork_core::lifecycle::plat::shown_ends(&c), [sha("h1")], "the map shows the head its mismatches are on");
    let a = &mismatch_asks(&s)[0];
    assert_eq!(a.color, Color::Yellow);
    assert!(a.text.starts_with("plat verify found 1 hard mismatch between D1's build ("), "{}", a.text);
    assert!(a.text.contains(&format!("1. {FINDING}")), "{}", a.text);
    let screen = screen(&s.state, &Outside::default(), s.ctx());
    let hand = screen.hands.iter().find(|h| h.ask == ask).unwrap();
    let labels: Vec<&str> = hand.offers.iter().map(|o| o.label.as_str()).collect();
    assert_eq!(labels, ["Fix code", "Accept & amend map"]);

    choose(&mut s, &ask, "fix");
    assert!(mismatch_asks(&s).is_empty());
    let c = s.card(CARD);
    assert_eq!((c.stage, c.revisions, c.gates.plat_mismatch.clone()), (Stage::Build, 1, None));
    let asked = s.engine_to(CARD, "builder").pop().unwrap();
    assert_eq!(asked.headline, "Fix plat verify's hard findings below (1)");
    assert!(asked.text.contains(&format!("1. {FINDING}")), "{}", asked.text);
    assert!(s.owed(BUILDER));
    let again = json!({"plat.mismatch": {"card": CARD, "ask": ask, "choice": "fix"}});
    assert!(s.operator(again).is_err(), "an answered ask is answered once");
}

#[test]
fn fix_code_before_a_rollover_asks_the_builder_in_its_session() {
    let mut s = Sim::new();
    let ask = mismatched(&mut s, true);
    assert!(s.card(CARD).gates.rollover.is_some(), "the rollover waits with the ask");
    choose(&mut s, &ask, "fix");
    let c = s.card(CARD);
    assert_eq!((c.plan.unwrap().current, c.revisions), (0, 0));
    assert!(c.gates.rollover.is_none());
    let asked = s.engine_to(CARD, "builder").pop().unwrap();
    assert_eq!(asked.headline, "Fix plat verify's hard findings");
    assert!(s.state.agents[BUILDER].fix_or_join.is_none(), "no fix round, so no fresh session");
}

#[test]
fn accept_and_amend_on_a_plat_store_verifies_the_same_head_again() {
    let mut s = Sim::new();
    store(&mut s);
    let ask = mismatched(&mut s, false);
    choose(&mut s, &ask, "amend");
    assert!(mismatch_asks(&s).is_empty());
    s.operator(json!({"say": {"place": CARD, "text": "How is it going?"}})).unwrap();
    assert!(!s.owed(BUILDER), "the builder waits while the amend writes the plan");
    let amend = amends(&mut s);
    assert_eq!(amend.len(), 1, "jobs {:?}", s.pending_jobs());
    s.end_job(&amend[0], json!({"amended": true, "lines": ["plan \"web-1\" D1: re-approved"]}));
    let c = s.card(CARD);
    assert_eq!((c.gates.plat_mismatch.clone(), c.revisions), (None, 0));
    let verify = verifies(&mut s);
    assert_eq!(verify.len(), 1, "jobs {:?}", s.pending_jobs());
    assert_eq!(verify[0].1, [sha("h1")]);
    s.end_job(&verify[0].0, json!({"findings": []}));
    assert_eq!(check_jobs(&mut s), 1);
}

#[test]
fn accept_and_amend_on_an_in_repo_map_asks_the_builder_to_commit_the_plan() {
    for rollover in [false, true] {
        let mut s = Sim::new();
        let ask = mismatched(&mut s, rollover);
        choose(&mut s, &ask, "amend");
        let id = amends(&mut s)[0].clone();
        s.end_job(&id, json!({"amended": true, "lines": []}));
        let c = s.card(CARD);
        assert_eq!((c.gates.plat_mismatch.clone(), c.revisions), (None, u32::from(!rollover)), "{rollover}");
        assert!(verifies(&mut s).is_empty(), "the amended plan is verified once it is committed: {rollover}");
        let asked = s.engine_to(CARD, "builder").pop().unwrap();
        assert!(asked.headline.starts_with("Commit the amended plat plan"), "{rollover}: {}", asked.headline);
        assert!(asked.text.contains("`.plat/plans/web-1.json`"), "{}", asked.text);
        assert!(s.owed(BUILDER), "{rollover}");
    }
}

#[test]
fn a_refused_or_failed_amend_raises_the_ask_again_under_its_words() {
    for refused in [true, false] {
        let mut s = Sim::new();
        let ask = mismatched(&mut s, false);
        choose(&mut s, &ask, "amend");
        let id = amends(&mut s)[0].clone();
        let words = "plan \"web-1\" D1: not amended: fix the code first";
        if refused {
            s.end_job(&id, json!({"amended": false, "lines": [words]}));
        } else {
            fail(&mut s, &id, words);
        }
        let asks = mismatch_asks(&s);
        assert_eq!(asks.len(), 1, "{refused}");
        assert_ne!(asks[0].id, ask, "a new ask, so an open map reloads: {refused}");
        assert!(asks[0].text.starts_with(&format!("plat didn't amend D1's plan:\n\n{words}\n\n")), "{}", asks[0].text);
        assert!(asks[0].text.contains(FINDING), "{}", asks[0].text);
        assert!(red_errors(&s).is_empty(), "{refused}");
        assert_eq!(s.card(CARD).gates.plat_mismatch.map(|m| m.ask), Some(asks[0].id.clone()));
        choose(&mut s, &asks[0].id, "fix");
        assert_eq!(s.card(CARD).revisions, 1, "{refused}");
    }
}

#[test]
fn a_mismatch_ask_goes_with_its_head_its_submission_or_delegation_off() {
    let mut s = Sim::new();
    mismatched(&mut s, false);
    s.operator(json!({"say": {"place": CARD, "text": "Fix the route yourself."}})).unwrap();
    s.built(CARD, "h2", "base1");
    assert!(mismatch_asks(&s).is_empty(), "a new head is verified for itself");
    assert_eq!(s.card(CARD).gates.plat_mismatch, None);
    assert_eq!(verifies(&mut s)[0].1, [sha("h2")]);

    let mut s = Sim::new();
    let ask = mismatched(&mut s, false);
    s.operator(json!({"brief": {"card": CARD}})).unwrap();
    assert!(mismatch_asks(&s).is_empty());
    assert_eq!(s.card(CARD).gates.plat_mismatch, None);
    let late = json!({"plat.mismatch": {"card": CARD, "ask": ask, "choice": "amend"}});
    assert!(s.operator(late).is_err());

    let mut s = Sim::new();
    mismatched(&mut s, false);
    delegated(&mut s);
    assert!(mismatch_asks(&s).is_empty());
    let c = s.card(CARD);
    assert_eq!((c.gates.plat_mismatch.clone(), c.revisions), (None, 1));
    let fix = s.engine_to(CARD, "builder").into_iter().rev().find(|m| m.headline.starts_with("Fix plat verify"));
    assert!(fix.is_some_and(|m| m.text.contains(FINDING)), "the findings go to the builder, as with delegation on");
}

#[test]
fn a_stopped_cards_mismatch_ask_closes_and_resume_verifies_its_head_again() {
    let mut s = Sim::new();
    let ask = mismatched(&mut s, false);
    s.operator(json!({"stop": {"card": CARD}})).unwrap();
    assert!(mismatch_asks(&s).is_empty(), "the ask closes when the card stops");
    assert_eq!(s.card(CARD).gates.plat_mismatch, None);
    s.operator(json!({"resume": {"card": CARD}})).unwrap();
    let again = verifies(&mut s);
    assert_eq!(again[0].1, [sha("h1")], "the same head is verified again");
    s.end_job(&again[0].0, json!({"findings": [FINDING]}));
    let asks = mismatch_asks(&s);
    assert_eq!(asks.len(), 1);
    assert_ne!(asks[0].id, ask, "its mismatches wait on a new ask");
}

#[test]
fn accept_and_amend_requires_a_captured_clean_checkout() {
    let mut s = Sim::new();
    let ask = mismatched(&mut s, false);
    s.operator(json!({"say": {"place": CARD, "text": "Fix the route yourself."}})).unwrap();
    let turn = s.turn_started(BUILDER);
    assert!(s.state.jobs[&turn].checkout_writer);
    let amend = json!({"plat.mismatch": {"card": CARD, "ask": ask, "choice": "amend"}});
    let refused = s.operator(amend.clone()).unwrap_err();
    assert!(refused.message.contains("is writing its checkout"), "{refused:?}");
    assert_eq!(mismatch_asks(&s).len(), 1, "the ask stays open");
    assert!(amends(&mut s).is_empty());

    let session = SessionSeen { started: true, ..SessionSeen::default() };
    let end = JobEnd::Finished { reply: Ok(reply("working", "Still working")), session };
    s.apply(Event::JobEnded { id: turn, end });
    s.answer_job(
        "bundle",
        |p| matches!(p, Purpose::Bundle { card, .. } if card.as_str() == CARD),
        json!({"branch": CARD, "head": sha("h1"), "clean": false, "dirty": ["src/route.rs"], "bundle": true}),
    );
    assert!(!s.card(CARD).gates.clean);
    let refused = s.operator(amend).unwrap_err();
    assert!(refused.message.contains("uncommitted changes"), "{refused:?}");
    assert_eq!(mismatch_asks(&s)[0].id, ask);
    assert!(amends(&mut s).is_empty());
    choose(&mut s, &ask, "fix");
}

#[test]
fn a_mismatch_ask_is_never_given_to_the_orchestrator() {
    let mut s = Sim::new();
    let ask = mismatched(&mut s, false);
    let refused = s.operator(json!({"give": {"ask": ask}})).unwrap_err();
    assert!(refused.message.contains("never given"), "{refused:?}");
    assert!(!mismatch_asks(&s)[0].given);
}

#[test]
fn only_the_operator_answers_a_mismatch_ask() {
    let mut s = Sim::new();
    let ask = mismatched(&mut s, false);
    let amend = json!({"plat.mismatch": {"card": CARD, "ask": ask, "choice": "amend"}});
    for from in [Sender::Agent(BUILDER.into()), Sender::Orchestrator("web".into())] {
        let refused = s.cmd(from.clone(), amend.clone()).unwrap_err();
        assert_eq!(refused.code, ErrorCode::Buzz, "{from:?}");
    }
    assert_eq!(mismatch_asks(&s).len(), 1);
    assert!(amends(&mut s).is_empty());
    let other = json!({"plat.mismatch": {"card": CARD, "ask": "web-1/plat-mismatch/9", "choice": "amend"}});
    assert!(s.operator(other).is_err(), "only the ask that is open is answered");
    s.operator(amend).unwrap();
    assert_eq!(amends(&mut s).len(), 1);
}

#[test]
fn a_verify_of_a_withdrawn_submission_counts_for_nothing() {
    let mut s = Sim::new();
    building(&mut s, &["Engine"]);
    s.built(CARD, "h1", "base1");
    let id = verifies(&mut s)[0].0.clone();
    s.operator(json!({"brief": {"card": CARD}})).unwrap();
    s.end_job(&id, json!({"findings": []}));
    let c = s.card(CARD);
    assert_eq!(c.stage, Stage::Brief);
    assert_eq!((c.gates.plat_verified, c.revisions), (None, 0));
    assert_eq!(check_jobs(&mut s), 0);
}

#[test]
fn a_failed_verify_raises_a_red_ask_that_resume_runs_again() {
    let mut s = Sim::new();
    building(&mut s, &["Engine"]);
    s.built(CARD, "h1", "base1");
    let id = verifies(&mut s)[0].0.clone();
    fail(&mut s, &id, "plat: no plat map here: run plat init");
    let red = red_errors(&s);
    assert_eq!(red.len(), 1, "{red:?}");
    assert!(red[0].contains("plat verify"), "{red:?}");
    s.operator(json!({"resume": {"card": CARD}})).unwrap();
    assert!(red_errors(&s).is_empty());
    let again = verifies(&mut s);
    assert_eq!(again.len(), 1, "jobs {:?}", s.pending_jobs());
    s.end_job(&again[0].0, json!({"findings": []}));
    assert_eq!(check_jobs(&mut s), 1);
}

#[test]
fn a_withdrawn_verify_that_fails_or_is_cut_raises_no_ask_and_never_runs_again() {
    for cut in [false, true] {
        let mut s = Sim::new();
        building(&mut s, &["Engine"]);
        s.built(CARD, "h1", "base1");
        let id = verifies(&mut s)[0].0.clone();
        s.operator(json!({"brief": {"card": CARD}})).unwrap();
        s.apply(Event::JobRunning { id: id.clone() });
        let end = if cut {
            JobEnd::Cut { session: SessionSeen::default() }
        } else {
            JobEnd::Failed { words: "plat: cannot read map.json".into() }
        };
        s.apply(Event::JobEnded { id, end });
        assert!(red_errors(&s).is_empty(), "cut: {cut}: {:?}", red_errors(&s));
        assert_eq!(s.card(CARD).failed_job, None, "cut: {cut}");
        assert!(verifies(&mut s).is_empty(), "cut: {cut}: jobs {:?}", s.pending_jobs());
    }
}

#[test]
fn a_new_plan_after_brief_asks_to_commit_its_stamped_plan() {
    let mut s = Sim::new();
    building(&mut s, &["Engine"]);
    s.built(CARD, "h1", "base1");
    s.operator(json!({"brief": {"card": CARD}})).unwrap();
    recap(&mut s);
    let id = checks(&mut s)[0].clone();
    s.end_job(&id, json!({"problems": []}));
    s.operator(json!({"approve": {"card": CARD}})).unwrap();
    assert_eq!(stamps(&mut s).len(), 1, "jobs {:?}", s.pending_jobs());
    let asked = s.engine_to(CARD, "builder").pop().unwrap().text;
    assert!(asked.contains("new plan is approved"), "{asked}");
    assert!(asked.contains("Commit `.plat/plans/web-1.json` exactly as the approve stamped it."), "{asked}");
}

// The card's head verified by plat, its checks passed and its candidate made on the base it holds, of `contents` or its
// head's own.
fn verified_candidate(s: &mut Sim, plat: bool, contents: Option<mork_types::review::Contents>) {
    if plat {
        building(s, &["Engine"]);
    } else {
        s.through_brief(CARD, "web");
    }
    s.built(CARD, "h1", "base1");
    if plat {
        let id = verifies(s)[0].0.clone();
        s.end_job(&id, json!({"findings": []}));
    }
    s.checks(CARD, 0, &[]);
    let c = s.card(CARD);
    let made = made(c.head, contents.unwrap_or(c.contents), Vec::new());
    s.answer_job("candidate", |p| matches!(p, Purpose::Candidate { .. }), json!(made));
}

fn made(commit: Option<Sha>, contents: mork_types::review::Contents, plat_refused: Vec<String>) -> Made {
    let tree = commit.as_ref().map(|h| format!("tree-{h}"));
    Made {
        cargo: false,
        diff_size: None,
        conflicts: Vec::new(),
        into_pushed: false,
        tree,
        commit,
        contents,
        review_changes: None,
        plat_refused,
    }
}

// The card verified on its candidate and landed on the local base.
fn landed(s: &mut Sim, plat: bool) {
    verified_candidate(s, plat, None);
    s.round_asked(CARD);
    s.round_ends(CARD, &[], &[]);
    s.suite(CARD, 0);
    let mv = s.action_of(|w| matches!(w, ActionWhat::MoveBase { card, .. } if card.as_str() == CARD)).id;
    s.returned(&mv, Ok(json!({"after": sha("h1")})));
    assert_eq!(s.stage(CARD), Stage::Done);
}

fn clone_removed(s: &Sim) -> bool {
    s.has_action(|w| matches!(w, ActionWhat::RemoveClone { card, .. } if card.as_str() == CARD))
}

fn applies(s: &mut Sim) -> Vec<(JobId, Purpose)> {
    let ids = s.open_jobs(|p| matches!(p, Purpose::PlatApply { card, .. } if card.as_str() == CARD));
    ids.into_iter().map(|id| (id.clone(), s.purpose(&id))).collect()
}

fn store(s: &mut Sim) {
    s.config.projects.get_mut("web").unwrap().plat_store = Some("/maps/web".into());
}

fn applied_rows(s: &Sim) -> Vec<Value> {
    let rows = s.journal.iter().filter(|(_, k, id, _)| k == "plat.applied" && id.as_deref() == Some(CARD));
    rows.map(|(_, _, _, data)| data.clone()).collect()
}

#[test]
fn a_plat_store_cards_plan_is_applied_after_it_lands_and_its_clone_goes_after() {
    let mut s = Sim::new();
    store(&mut s);
    landed(&mut s, true);
    assert!(!clone_removed(&s), "the clone stays for plat apply");
    let apply = applies(&mut s);
    assert_eq!(apply.len(), 1, "jobs {:?}", s.pending_jobs());
    assert_eq!(apply[0].1, Purpose::PlatApply { card: CARD.into(), ends: vec![sha("h1")], keep: false });
    s.end_job(&apply[0].0, json!({"applied": true}));
    assert_eq!(applied_rows(&s), [json!({})]);
    assert!(clone_removed(&s));
    assert!(s.engine_to(CARD, "operator").iter().all(|m| !m.text.contains("plat apply")));
}

#[test]
fn a_refused_or_failed_apply_after_landing_tells_the_operator_and_the_clone_still_goes() {
    for refused in [true, false] {
        let mut s = Sim::new();
        store(&mut s);
        landed(&mut s, true);
        let id = applies(&mut s)[0].0.clone();
        if refused {
            s.end_job(&id, json!({"applied": false, "findings": [FINDING]}));
        } else {
            fail(&mut s, &id, "plat: cannot read map.json");
        }
        assert!(applied_rows(&s).is_empty(), "only an applied plan is journaled");
        assert!(clone_removed(&s), "refused: {refused}");
        let told = s.engine_to(CARD, "operator").pop().unwrap().text;
        let (why, then) = if refused {
            (FINDING, "The map is unchanged and its plan stays at `/maps/web/plans/web-1.json`.")
        } else {
            (
                "plat apply couldn't run: plat: cannot read map.json",
                "plat apply may have stopped partway: check `/maps/web/map.json`",
            )
        };
        assert!(told.contains(why) && told.contains(then), "{told}");
        assert!(red_errors(&s).is_empty(), "a landed card raises no ask: {:?}", red_errors(&s));
    }
}

#[test]
fn an_in_repo_or_plain_cards_clone_goes_as_it_lands() {
    for plat in [true, false] {
        let mut s = Sim::new();
        landed(&mut s, plat);
        assert!(clone_removed(&s), "plat: {plat}");
        assert!(applies(&mut s).is_empty());
    }
}

#[test]
fn a_pr_merged_outside_applies_its_plan_before_its_clone_is_bundled_and_kept() {
    let mut s = Sim::new();
    store(&mut s);
    let github = json!({"kind": "github", "owner": "example", "repo": "repo", "token": "/token"});
    s.config.projects.get_mut("web").unwrap().forge = serde_json::from_value(github).unwrap();
    verified_candidate(&mut s, true, None);
    s.round_asked(CARD);
    s.round_ends(CARD, &[], &[]);
    s.suite(CARD, 0);
    s.pr_read(CARD, true);
    let c = s.card(CARD);
    let seen = PrSeen {
        pr: c.pr.unwrap(),
        state: PrState::Merged,
        approved: false,
        head: c.pushed.unwrap(),
        dest: Some("master".into()),
        merge_commit: Some(sha("merged")),
        merge_parents: vec![sha("base1"), sha("h1")],
    };
    s.apply(Event::PrRead { card: c.id, seen, before_merge: false });
    assert_eq!(s.stage(CARD), Stage::Done);
    let bundles = |s: &mut Sim| s.open_jobs(|p| matches!(p, Purpose::Bundle { card, .. } if card.as_str() == CARD));
    assert!(bundles(&mut s).is_empty(), "the clone is kept only once plat apply ran");
    let apply = applies(&mut s);
    assert_eq!(apply[0].1, Purpose::PlatApply { card: CARD.into(), ends: vec![sha("h1")], keep: true });
    s.end_job(&apply[0].0, json!({"applied": true}));
    assert_eq!(bundles(&mut s).len(), 1);
    assert!(!clone_removed(&s));
}

#[test]
fn a_refused_apply_on_its_candidate_returns_the_card_to_its_builder() {
    let mut s = Sim::new();
    building(&mut s, &["Engine"]);
    s.built(CARD, "h1", "base1");
    let id = verifies(&mut s)[0].0.clone();
    s.end_job(&id, json!({"findings": []}));
    s.checks(CARD, 0, &[]);
    let refused = made(None, Default::default(), vec![FINDING.to_owned()]);
    s.answer_job("candidate", |p| matches!(p, Purpose::Candidate { .. }), json!(refused));
    s.settle_actions();
    let c = s.card(CARD);
    assert_eq!((c.stage, c.landing), (Stage::Build, None));
    s.imported(CARD);
    let asked = s.engine_to(CARD, "builder").pop().unwrap();
    assert_eq!(asked.headline, "Returned from verification");
    assert!(
        asked.text.contains(&format!("1. {FINDING}")) && asked.text.contains("plat apply refused"),
        "{}",
        asked.text
    );
    assert!(s.owed(BUILDER));
}

fn train_checks(s: &mut Sim, commit: &Sha, tree: &str) {
    let check = s.open_jobs(|p| matches!(p, Purpose::TrainRun { card, checks: true, .. } if card.as_str() == CARD));
    let at = Checkout { head: Some(commit.clone()), tree: Some(tree.into()), tracked_clean: true, clean: true };
    let report = json!({"status": 0, "findings": [], "base": sha("base2"), "head": commit});
    let checks = CheckRun {
        head: commit.clone(),
        exit: Some(0),
        report: Some(report),
        failure_output: None,
        folder_commit: "c1".into(),
        folder_dirty: false,
        located: Vec::new(),
        folder_moved: false,
    };
    let run = FinalRun {
        head: commit.clone(),
        before: at.clone(),
        after: at,
        checks: Some(checks),
        ran: true,
        exit: Some(0),
        output: String::new(),
        phase: None,
        failing: None,
        logs: Default::default(),
    };
    s.end_job(&check[0], json!(run));
}

// Whether the card, verified with a map among its changes, goes back for a round when another card's landing moves the
// base under it and only its map changes; and whether its remade candidate goes on to its suite.
fn sent_back_for_a_map(plat: bool) -> (bool, bool) {
    let mut s = Sim::new();
    let mut with_map = common::contents("h1", &["src/a.rs"]);
    with_map.insert(".plat/map.json".into(), "100644 map-1".into());
    verified_candidate(&mut s, plat, Some(with_map.clone()));
    s.round_asked(CARD);
    s.round_ends(CARD, &[], &[]);
    s.suite(CARD, 0);
    let mv = s.action_of(|w| matches!(w, ActionWhat::MoveBase { card, .. } if card.as_str() == CARD)).id;
    s.returned(&mv, Ok(json!({"base_moved": true, "base_tip": sha("base2")})));
    with_map.insert(".plat/map.json".into(), "100644 map-2".into());
    let merged = sha("merged");
    let again = made(Some(merged.clone()), with_map, Vec::new());
    s.answer_job(
        "remade candidate",
        |p| matches!(p, Purpose::Candidate { on, .. } if *on == sha("base2")),
        json!(again),
    );
    train_checks(&mut s, &merged, &format!("tree-{merged}"));
    let back = s.journal.iter().any(|(_, k, id, _)| k == "merge.reverify" && id.as_deref() == Some(CARD));
    let suite = |p: &Purpose| matches!(p, Purpose::TrainRun { card, checks: false, commit, .. } if card.as_str() == CARD && *commit == merged);
    (back, !s.open_jobs(suite).is_empty())
}

#[test]
fn an_in_repo_plat_cards_map_alone_sends_it_back_for_no_round() {
    assert_eq!(sent_back_for_a_map(true), (false, true), "the map is Mork's fold of the approved plan");
    assert!(sent_back_for_a_map(false).0, "on any other card the file is the card's own");
}

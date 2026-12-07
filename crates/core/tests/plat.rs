// fac-945: a plat card's recap reaches the approve ask once its draft checks clean, its approve stamps the draft before
// the build turn, and each built head passes plat verify before its rollover or checks; a card of no plat map is as before.

// why: test code: a failed unwrap is the test failing.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::{Sim, reply, sha};
use mork_core::decide::{Event, JobEnd};
use mork_types::ask::{AskKind, Color};
use mork_types::card::Stage;
use mork_types::state::Sender;
use mork_types::work::Purpose;
use mork_types::{JobId, Sha};
use serde_json::json;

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
    assert!(!s.owed(BUILDER), "the build turn waits for the owed stamp");
    let ids = stamps(&mut s);
    assert_eq!(ids.len(), 1, "jobs {:?}", s.pending_jobs());
    assert!(!s.owed(BUILDER), "the build turn waits for the running stamp");
    s.end_job(&ids[0], json!({}));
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
    let mut s = Sim::new();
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
    s.built(CARD, "h2", "base1");
    assert_eq!(s.stage(CARD), Stage::Checks);
    assert_eq!(check_jobs(&mut s), 0, "the checks wait for plat verify");
    let verify = verifies(&mut s);
    assert_eq!(verify.len(), 1, "jobs {:?}", s.pending_jobs());
    assert_eq!(verify[0].1, [sha("h1"), sha("h2")]);
    s.end_job(&verify[0].0, json!({"findings": []}));
    assert_eq!(s.card(CARD).gates.plat_verified, Some(sha("h2")));
    assert_eq!(check_jobs(&mut s), 1);
}

#[test]
fn hard_findings_before_the_checks_are_a_fix_round() {
    let mut s = Sim::new();
    building(&mut s, &["Engine"]);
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

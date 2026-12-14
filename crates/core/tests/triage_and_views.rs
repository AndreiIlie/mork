// Pure state-machine tests for engine-native findings triage, four-step pipeline, and folded branch reviews (fac-680).

// why: test code: a failed unwrap is the test failing.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::{Sim, reply};
use mork_core::decide::{Event, JobEnd, SessionSeen};
use mork_core::views::outside::Outside;
use mork_core::views::place::place;
use mork_core::views::screen::screen;
use mork_types::ask::{AskKind, Color};
use mork_types::card::{Landing, Stage};
use mork_types::state::{MessageKind, Sender};
use mork_types::view::{StageAt, SuiteProgress};
use mork_types::work::{Checkout, FinalRun, Purpose};
use serde_json::{Value, json};

const CARD: &str = "web-1";

fn f(file: &str, line: u32, summary: &str, proof: &str) -> Value {
    json!({"file": file, "line": line, "summary": summary, "proof": proof})
}

// A red triage: round 1 fails with `findings`, straight to the builder, and round 2 on its next head repeats every
// one unresolved, which stalls the review.
fn to_failed_round(s: &mut Sim, suite_exit: i32, findings: &[Value]) {
    s.through_brief(CARD, "web");
    failed_round(s, "h1", findings);
    s.suite(CARD, 0);
    assert!(s.card(CARD).triage.is_none(), "an ordinary failed round opens no triage");
    s.imported(CARD);
    let repeated: Vec<Value> = (1..).zip(findings).map(|(n, f)| repeat(n, f)).collect();
    failed_round(s, "h2", &repeated);
    s.suite(CARD, suite_exit);
    assert!(s.card(CARD).triage.is_some_and(|t| t.stalemate));
}

fn repeat(n: u32, finding: &Value) -> Value {
    let mut again = finding.clone();
    again["summary"] = json!(format!("#{n} {}", finding["summary"].as_str().unwrap()));
    again
}

fn failed_round(s: &mut Sim, head: &str, findings: &[Value]) {
    s.built(CARD, head, "base1");
    s.checks(CARD, 0, &[]);
    s.candidate(CARD);
    s.round_asked(CARD);
    s.round_ends(CARD, &[], findings);
    s.proofs_copied();
}

#[test]
fn triage_validation_refuses_bad_input_and_wrong_sender() {
    let mut s = Sim::new();
    to_failed_round(&mut s, 0, &[f("src/a.rs", 3, "First bug", "p1"), f("src/b.rs", 9, "Second bug", "p2")]);
    assert!(s.card(CARD).triage.is_some());
    assert!(!s.owed(&format!("{CARD}/builder")));

    assert!(s.operator(json!({"triage": {"card": CARD, "fix": ["1"]}})).is_err());
    assert!(s.operator(json!({"triage": {"card": CARD, "fix": ["1", "2"], "decline": ["2"]}})).is_err());
    assert!(s.operator(json!({"triage": {"card": CARD, "fix": ["1", "9"]}})).is_err());
    assert!(s.operator(json!({"triage": {"card": CARD, "fix": ["1", "abc"]}})).is_err());
    assert!(
        s.cmd(Sender::Agent(format!("{CARD}/builder").into()), json!({"triage": {"card": CARD, "fix": ["1", "2"]}}))
            .is_err()
    );
    assert!(s.cmd(Sender::Orchestrator("ex".into()), json!({"triage": {"card": CARD, "fix": ["1", "2"]}})).is_err());
}

#[test]
fn a_red_triage_offers_nothing_and_survives_pause_and_resume() {
    let mut s = Sim::new();
    to_failed_round(&mut s, 0, &[f("src/a.rs", 3, "First bug", "p1"), f("src/b.rs", 9, "Second bug", "p2")]);
    let ask_id = s.card(CARD).triage.unwrap().ask;
    assert!(s.operator(json!({"ack": {"ask": ask_id}})).is_err());
    let sc = screen(&s.state, &Outside::default(), s.ctx());
    let hand = sc.hands.iter().find(|h| h.ask == ask_id).unwrap();
    assert_eq!(hand.kind, AskKind::Triage);
    let labels: Vec<&str> = hand.offers.iter().map(|o| o.label.as_str()).collect();
    assert!(hand.given && labels.is_empty(), "a red triage waits for the orchestrator: {labels:?}");
    let assert_waiting_on_rail = |s: &Sim| {
        let overview = place(&s.state, CARD, Some(100), &timeline_outside(s), s.ctx()).overview.unwrap();
        assert_eq!(
            overview_labels(&overview),
            ["Spec", "Implementation", "Verify · Round 1", "Fix", "Verify · Round 2"]
        );
        assert_eq!(overview.stages[4].at, mork_types::view::OverviewStageAt::Current);
    };
    assert_waiting_on_rail(&s);

    s.operator(json!({"stop": {"card": CARD}})).unwrap();
    assert!(s.card(CARD).triage.is_some(), "stop must keep triage open");
    assert_waiting_on_rail(&s);
    assert!(s.operator(json!({"triage": {"card": CARD, "fix": ["1", "2"]}})).is_err());
    s.operator(json!({"resume": {"card": CARD}})).unwrap();
    assert!(s.card(CARD).triage.is_some(), "resume must keep triage open");
    assert_waiting_on_rail(&s);

    s.cmd(Sender::Orchestrator("web".into()), json!({"triage": {"card": CARD, "fix": ["1"], "builder": ["2"]}}))
        .unwrap();
    assert!(s.card(CARD).triage.is_none());
    let overview = place(&s.state, CARD, Some(100), &timeline_outside(&s), s.ctx()).overview.unwrap();
    assert_eq!(
        overview_labels(&overview),
        ["Spec", "Implementation", "Verify · Round 1", "Fix", "Verify · Round 2", "Fix"]
    );
}

#[test]
fn triage_all_declined_with_passing_suite_restarts_verification_without_builder() {
    let mut s = Sim::new();
    to_failed_round(&mut s, 0, &[f("src/a.rs", 3, "Style nit", "p1"), f("src/b.rs", 9, "Another nit", "p2")]);
    let rc = s.review_card(CARD);
    let reqs_before = s.engine_to(CARD, "builder").len();

    s.operator(json!({"triage": {"card": CARD, "decline": ["1", "2"]}})).unwrap();
    assert!(s.card(CARD).triage.is_none());
    let raised = &s.card(&rc).review.unwrap().raised;
    assert!(raised.iter().all(|r| r.resolved && r.declined));
    assert_eq!(s.engine_to(CARD, "builder").len(), reqs_before, "all-declined pass must not wake the builder");
    assert_eq!(s.stage(CARD), Stage::Merging, "checks stand so card goes straight back to verification");
}

fn suite_with_log(s: &mut Sim, card: &str, exit: i32, log_path: &str) {
    let pick = |p: &Purpose| {
        p.card().is_some_and(|c| c.as_str() == card)
            && matches!(p, Purpose::TrainRun { checks: false, unwalled: false, .. })
    };
    let id = s.open_jobs(pick)[0].clone();
    let Purpose::TrainRun { commit, .. } = s.purpose(&id) else { unreachable!() };
    let tree = match s.card(card).landing {
        Some(Landing::Test(k) | Landing::Review(k)) => k.tree,
        l => panic!("{card} isn't under test: {l:?}"),
    };
    let at = Checkout { head: Some(commit.clone()), tree, tracked_clean: true, clean: true };
    let logs = [(mork_types::CardId::new(card), log_path.to_owned())].into_iter().collect();
    let run = FinalRun {
        head: commit,
        before: at.clone(),
        after: at,
        checks: None,
        ran: true,
        exit: Some(exit),
        output: format!("SUITE-OUTPUT exit {exit}\nThe full log: /tmp/raw.log"),
        phase: Some("walled".into()),
        install: None,
        failing: None,
        logs,
    };
    s.end_job(&id, json!(run));
    s.settle_actions();
}

#[test]
fn triage_mixed_and_suite_failure_send_one_builder_request() {
    let mut s = Sim::new();
    let findings = [
        f("src/a.rs", 3, "Fix this", "p1"),
        f("src/b.rs", 9, "Skip this", "p2"),
        f("src/c.rs", 12, "Weigh this", "p3"),
    ];
    s.through_brief(CARD, "web");
    failed_round(&mut s, "h1", &findings);
    s.suite(CARD, 0);
    s.imported(CARD);
    let repeated: Vec<Value> = (1..).zip(&findings).map(|(n, f)| repeat(n, f)).collect();
    failed_round(&mut s, "h2", &repeated);
    suite_with_log(&mut s, CARD, 1, "/m/clones/ex-1/.git/mork/suite-logs/run-1.log");
    assert!(s.card(CARD).triage.as_ref().unwrap().suite_failure.is_some());
    assert!(!s.owed(&format!("{CARD}/builder")), "suite failure must wait for triage");

    let reqs_before = s.engine_to(CARD, "builder").into_iter().filter(|m| m.kind == MessageKind::Request).count();
    s.operator(json!({"triage": {"card": CARD, "fix": ["1"], "decline": ["2"], "builder": ["3"]}})).unwrap();
    s.imported(CARD);
    let reqs: Vec<_> = s.engine_to(CARD, "builder").into_iter().filter(|m| m.kind == MessageKind::Request).collect();
    assert_eq!(reqs.len(), reqs_before + 1, "mixed triage + suite failure must send exactly one request");
    let last = reqs.last().unwrap();
    assert!(last.text.contains("1. (#1) [fix] src/a.rs:3: Fix this"), "{}", last.text);
    assert!(last.text.contains("3. (#3) [yours to decide] src/c.rs:12: Weigh this"), "{}", last.text);
    assert!(last.text.contains("Declined and already closed: #2"), "{}", last.text);
    assert!(!last.text.contains("Skip this"), "declined finding must not be in the builder's list: {}", last.text);
    assert!(last.text.contains("SUITE-OUTPUT exit 1"), "suite failure must travel in the same request: {}", last.text);
    assert!(
        last.text.contains("The full log: .git/mork/suite-logs/run-1.log in your clone"),
        "suite log pointer must travel in the same request, named from the clone's root: {}",
        last.text
    );

    // All declined with a failed suite sends the suite failure alone in one builder request.
    let mut s2 = Sim::new();
    to_failed_round(&mut s2, 1, &[f("src/a.rs", 3, "Nit", "p1")]);
    let reqs2_before = s2.engine_to(CARD, "builder").into_iter().filter(|m| m.kind == MessageKind::Request).count();
    s2.operator(json!({"triage": {"card": CARD, "decline": ["1"]}})).unwrap();
    s2.imported(CARD);
    let reqs2: Vec<_> = s2.engine_to(CARD, "builder").into_iter().filter(|m| m.kind == MessageKind::Request).collect();
    assert_eq!(reqs2.len(), reqs2_before + 1);
    let req2 = reqs2.last().unwrap();
    assert!(
        !req2.text.contains("Review round"),
        "all-declined + failed suite must send suite failure alone: {}",
        req2.text
    );
    assert!(req2.text.contains("SUITE-OUTPUT exit 1"), "{}", req2.text);
}

#[test]
fn triage_records_what_each_declined_finding_said() {
    let mut s = Sim::new();
    to_failed_round(&mut s, 0, &[f("src/a.rs", 3, "Style nit", "p1"), f("src/b.rs", 9, "Real bug", "p2")]);
    s.operator(json!({"triage": {"card": CARD, "fix": ["2"], "decline": ["1"]}})).unwrap();
    let (_, _, _, data) = s.journal.iter().rev().find(|j| j.1 == "review.triaged").unwrap();
    assert_eq!(data["declined"], json!([{"n": 1, "file": "src/a.rs", "line": 3, "summary": "Style nit"}]));
}

#[test]
fn triage_excludes_pre_resolved_from_record_and_reply() {
    let mut s = Sim::new();
    to_failed_round(&mut s, 0, &[f("src/a.rs", 3, "Bug 1", "p1"), f("src/b.rs", 9, "Bug 2", "p2")]);
    let rc = s.review_card(CARD);
    s.operator(json!({"resolve": {"card": rc, "n": 2}})).unwrap();
    let ans = s.operator(json!({"triage": {"card": CARD, "fix": ["1"], "decline": ["2"]}})).unwrap();
    assert_eq!(ans["triage"]["fix"], json!([1]));
    assert_eq!(ans["triage"]["decline"], json!([]));
}

#[test]
fn triage_withdraws_on_built_brief_mock_and_close() {
    let mut s = Sim::new();
    to_failed_round(&mut s, 0, &[f("src/a.rs", 3, "Bug", "p1")]);
    let ask_id = s.card(CARD).triage.unwrap().ask;
    s.operator(json!({"say": {"place": CARD, "text": "rebuild"}})).unwrap();
    s.built(CARD, "h2", "base1");
    assert!(s.card(CARD).triage.is_none());
    assert!(!s.state.asks[&ask_id].open);

    let mut s2 = Sim::new();
    to_failed_round(&mut s2, 0, &[f("src/a.rs", 3, "Bug", "p1")]);
    let ask2 = s2.card(CARD).triage.unwrap().ask;
    s2.operator(json!({"brief": {"card": CARD}})).unwrap();
    assert!(s2.card(CARD).triage.is_none());
    assert!(!s2.state.asks[&ask2].open);

    let mut s3 = Sim::new();
    to_failed_round(&mut s3, 0, &[f("src/a.rs", 3, "Bug", "p1")]);
    let ask3 = s3.card(CARD).triage.unwrap().ask;
    s3.operator(json!({"close": {"card": CARD, "why": "not needed"}})).unwrap();
    assert!(s3.card(CARD).triage.is_none());
    assert!(!s3.state.asks[&ask3].open);
}

#[test]
fn views_fold_branch_review_and_map_hands_to_parent() {
    let mut s = Sim::new();
    to_failed_round(&mut s, 0, &[f("src/a.rs", 3, "Race condition", "proof text")]);
    let rc = s.review_card(CARD);

    let sc = screen(&s.state, &Outside::default(), s.ctx());
    let board = sc.boards.iter().find(|b| b.project.as_str() == "web").unwrap();
    assert!(board.live.cards.iter().any(|r| r.id.as_str() == CARD));
    assert!(!board.live.cards.iter().any(|r| r.id.as_str() == rc), "folded review must not appear on board");
    let rc_row = sc.rooms.iter().find(|r| r.place.as_str() == rc).expect("folded review room stays under parent");
    assert_eq!(rc_row.under.as_ref().map(|u| u.card.as_str()), Some(CARD));

    let parent_row = board.live.cards.iter().find(|r| r.id.as_str() == CARD).unwrap();
    let live = parent_row.live.as_ref().unwrap();
    assert_eq!(live.stage, "Verify · Round 2");
    assert_eq!(live.light, Some(Color::Grey), "a triage given to the orchestrator lights nothing for the operator");

    let rpv = place(&s.state, &rc, None, &Outside::default(), s.ctx());
    assert_eq!(rpv.card.as_ref().unwrap().parent.as_ref().map(|c| c.as_str()), Some(CARD));

    s.operator(json!({"say": {"place": rc, "text": "ping"}})).unwrap();
    let mut ask_reply = reply("working", "Question");
    ask_reply["hand"]["message"] = json!("Keep going?");
    ask_reply["hand"]["ask"] = json!(true);
    s.turn(&format!("{rc}/foreman"), ask_reply);
    let sc2 = screen(&s.state, &Outside::default(), s.ctx());
    let rev_hand = sc2.hands.iter().find(|h| h.place.as_str() == rc).unwrap();
    assert_eq!(rev_hand.card.as_ref().map(|c| c.as_str()), Some(CARD));
}

#[test]
fn views_expose_four_step_pipeline_rounds_and_triage() {
    let mut s = Sim::new();
    to_failed_round(&mut s, 0, &[f("src/a.rs", 3, "Race condition", "proof text")]);
    let rc = s.review_card(CARD);

    let pv = place(&s.state, CARD, None, &Outside::default(), s.ctx());
    let header = pv.card.as_ref().unwrap();
    let labels: Vec<&str> = header.pipeline.iter().map(|m| m.label.as_str()).collect();
    assert_eq!((header.parent.as_ref(), labels), (None, vec!["Spec", "Build", "Verify", "Land"]));
    let v = &header.pipeline[2];
    assert_eq!(
        (v.kind, v.at, v.count.as_deref(), v.sub.as_deref()),
        (
            mork_types::view::StageKind::Verify,
            StageAt::Current,
            Some("Round 2"),
            Some("stalemate · 1 finding waits for orchestrator"),
        )
    );

    let review = pv.review.as_ref().expect("folded review seats");
    assert_eq!(
        (review.card.as_str(), review.round, review.foreman.as_ref().map(|f| f.agent.as_str())),
        (rc.as_str(), 2, Some(format!("{rc}/foreman").as_str()))
    );

    let rounds: Vec<_> = pv.overview.as_ref().unwrap().stages.iter().filter_map(|st| st.round.as_ref()).collect();
    assert_eq!(rounds.len(), 2);
    let f0 = &rounds[0].findings[0];
    assert_eq!(
        (rounds[0].verdict.as_str(), f0.summary.as_str(), f0.proof.as_str()),
        ("failed", "Race condition", "proof text")
    );

    let triage = pv.triage.as_ref().expect("open triage view");
    assert_eq!((triage.round, triage.findings[0].proof.as_str()), (2, "proof text"));

    // Spec room must not serialize the build room's triage payload (#17).
}

#[test]
fn timeline_splits_merging_into_verify_and_land_across_pause_and_reverify() {
    use mork_core::views::timeline::{points, totals};
    let rows = [
        (0, "card.stage", json!({"stage": "merging", "paused": false})),
        (100, "merge.tested", json!({})),
        (150, "card.stage", json!({"stage": "merging", "paused": true})),
        (200, "card.stage", json!({"stage": "merging", "paused": false})),
        (260, "merge.reverify", json!({})),
        (300, "card.landed", json!({})),
    ];
    let borrowed: Vec<(i64, &str, &Value)> = rows.iter().map(|(t, k, v)| (*t, *k, v)).collect();
    let (pts, _) = points(&borrowed);
    let tot = totals(&pts, 400);
    assert_eq!(tot.stages.get("verify").copied(), Some(140), "{:?}", tot.stages);
    assert_eq!(tot.stages.get("land").copied(), Some(110), "{:?}", tot.stages);
    assert_eq!(tot.paused, 50);
}

fn timeline_outside(s: &Sim) -> Outside {
    let rows: Vec<(i64, &str, &Value)> = s
        .journal
        .iter()
        .filter(|(_, _, c, _)| c.as_deref() == Some(CARD))
        .map(|(t, k, _, d)| (*t, k.as_str(), d))
        .collect();
    let from = rows.iter().rposition(|(_, k, _)| *k == "card.start").unwrap_or(0);
    let mut o = Outside::default();
    o.timelines.insert(CARD.into(), mork_core::views::timeline::points(&rows[from..]).0);
    o
}

fn overview_labels(o: &mork_types::view::OverviewView) -> Vec<&str> {
    overview_labels_of(&o.stages)
}

fn overview_labels_of(stages: &[mork_types::view::OverviewStage]) -> Vec<&str> {
    stages.iter().map(|st| st.label.as_str()).collect()
}

#[test]
fn overview_marks_interrupted_land_visits_and_the_eventual_landing() {
    use mork_types::view::OverviewStageAt::{BaseMoved, Current, Failed, Passed};

    let mut s = Sim::new();
    s.through_brief(CARD, "web");
    let mut card = s.card(CARD);
    let mut advance = |kind: &str, data, stage| {
        s.now += 1000;
        s.journal.push((s.now, kind.to_owned(), Some(CARD.to_owned()), data));
        card.stage = stage;
        s.state.cards.insert(card.id.clone(), card.clone());
        place(&s.state, CARD, None, &timeline_outside(&s), s.ctx()).overview.unwrap().stages
    };

    for (exit, data, stage, label, status, summary) in [
        ("card.stage", json!({"stage": "build"}), Stage::Build, "Build", Failed, ""),
        ("merge.reverify", json!({}), Stage::Merging, "Verify", Failed, ""),
        ("merge.reverify", json!({"base_moved": true}), Stage::Merging, "Verify", BaseMoved, "base moved"),
    ] {
        advance("card.stage", json!({"stage": "merging"}), Stage::Merging);
        advance("merge.tested", json!({}), Stage::Merging);
        let rows = advance(exit, data, stage);
        let current = rows.last().unwrap();
        let interrupted = &rows[rows.len() - 2];
        assert_eq!((current.label.as_str(), current.at), (label, Current));
        assert_eq!(
            (interrupted.label.as_str(), interrupted.at, interrupted.summary.as_str()),
            ("Land", status, summary)
        );
        assert_eq!(interrupted.end_ms, Some(current.start_ms));
    }

    let queued = advance("merge.tested", json!({}), Stage::Merging);
    assert_eq!(queued.last().unwrap().at, Current);
    let done = advance("card.landed", json!({}), Stage::Done);
    let visits: Vec<_> = done.iter().filter(|row| row.label == "Land").map(|row| row.at).collect();
    assert_eq!(visits, [Failed, Failed, BaseMoved, Passed]);
    // The deliverable stands in for the Build it ran in; the return from Land stays a Build.
    assert_eq!(overview_labels_of(&done)[..3], ["Spec", "Implementation", "Verify"]);
}

#[test]
fn overview_stages_carry_a_failed_round_and_its_successor() {
    use mork_types::view::{OverviewStageAt, OverviewStageKind};

    let mut s = Sim::new();
    to_failed_round(&mut s, 0, &[f("src/a.rs", 3, "Bug 1", "p1"), f("src/b.rs", 9, "Bug 2", "p2")]);

    let pv = place(&s.state, CARD, Some(100), &timeline_outside(&s), s.ctx());
    let ov = pv.overview.as_ref().expect("card room carries overview");
    assert_eq!(overview_labels(ov), vec!["Spec", "Implementation", "Verify · Round 1", "Fix", "Verify · Round 2"]);
    assert_eq!(ov.stages[4].at, OverviewStageAt::Current);
    assert_eq!(ov.stages[4].summary, "stalemate · 2 to triage");
    assert!(place(&s.state, &format!("{CARD}/spec"), Some(100), &timeline_outside(&s), s.ctx()).overview.is_none());

    s.operator(json!({"triage": {"card": CARD, "fix": ["1"], "decline": ["2"]}})).unwrap();
    s.imported(CARD);
    let spawned = s
        .cmd(
            mork_types::state::Sender::Agent(format!("{CARD}/builder").into()),
            json!({"spawn": {"card": CARD, "role": "researcher", "task": "check fix", "difficulty": "code=2.0"}}),
        )
        .unwrap();
    let child = spawned["spawn"]["agent"].as_str().unwrap().to_owned();
    let pv_fix = place(&s.state, CARD, Some(100), &timeline_outside(&s), s.ctx());
    let ov_fix = pv_fix.overview.as_ref().unwrap();
    assert_eq!(
        overview_labels(ov_fix),
        vec!["Spec", "Implementation", "Verify · Round 1", "Fix", "Verify · Round 2", "Fix"]
    );
    assert_eq!(ov_fix.stages[4].at, OverviewStageAt::Failed);
    assert_eq!((ov_fix.stages[5].kind, ov_fix.stages[5].at), (OverviewStageKind::Fix, OverviewStageAt::Current));
    assert_eq!(ov_fix.stages[5].seats.iter().map(|a| a.as_str()).collect::<Vec<_>>(), [child.as_str()]);

    s.built(CARD, "h3", "base1");
    s.checks(CARD, 0, &[]);
    s.candidate(CARD);
    s.round_asked(CARD);

    let pv2 = place(&s.state, CARD, Some(100), &timeline_outside(&s), s.ctx());
    let ov2 = pv2.overview.as_ref().unwrap();
    assert_eq!(
        overview_labels(ov2),
        vec!["Spec", "Implementation", "Verify · Round 1", "Fix", "Verify · Round 2", "Fix", "Verify · Round 3"]
    );
    assert_eq!(ov2.stages[4].at, OverviewStageAt::Failed);
    assert_eq!(ov2.stages[4].summary, "1 declined, 1 open");
    assert_eq!((ov2.stages[5].kind, ov2.stages[5].at), (OverviewStageKind::Fix, OverviewStageAt::Passed));
    assert_eq!(ov2.stages[5].seats.iter().map(|a| a.as_str()).collect::<Vec<_>>(), [child.as_str()]);
    assert_eq!(ov2.stages[6].at, OverviewStageAt::Current);
}

#[test]
fn overview_fix_stage_skips_triage_fast_pass_and_emits_on_direct_return() {
    use mork_types::view::{OverviewStageAt, OverviewStageKind};

    // All findings declined with passing suite fast-passes without emitting a second Fix stage.
    let mut s = Sim::new();
    to_failed_round(&mut s, 0, &[f("src/a.rs", 3, "Nit", "p1")]);
    s.operator(json!({"triage": {"card": CARD, "decline": ["1"]}})).unwrap();
    let ov_fast = place(&s.state, CARD, Some(100), &timeline_outside(&s), s.ctx()).overview.unwrap();
    let fixes = ov_fast.stages.iter().filter(|st| st.kind == OverviewStageKind::Fix).count();
    assert_eq!(fixes, 1, "{:?}", overview_labels(&ov_fast));

    // Suite failure with a passing review returns straight to the builder with an immediate Fix stage.
    let mut s2 = Sim::new();
    s2.through_brief(CARD, "web");
    s2.built(CARD, "h1", "base1");
    s2.checks(CARD, 0, &[]);
    s2.candidate(CARD);
    s2.round_asked(CARD);
    s2.round_ends(CARD, &[], &[]);
    s2.suite(CARD, 1);
    let ov_suite = place(&s2.state, CARD, Some(100), &timeline_outside(&s2), s2.ctx()).overview.unwrap();
    assert_eq!(overview_labels(&ov_suite), vec!["Spec", "Implementation", "Verify · Round 1", "Fix"]);
    assert_eq!(ov_suite.stages[2].at, OverviewStageAt::Failed);
    assert_eq!((ov_suite.stages[3].kind, ov_suite.stages[3].at), (OverviewStageKind::Fix, OverviewStageAt::Current));
}

#[test]
fn overview_checks_failure_unasked_round_and_restarted_review_run() {
    let mut s = Sim::new();
    s.through_brief(CARD, "web");
    s.built(CARD, "h1", "base1");
    let ov_checks = place(&s.state, CARD, Some(100), &timeline_outside(&s), s.ctx()).overview.unwrap();
    assert_eq!(overview_labels(&ov_checks), vec!["Spec", "Implementation"]);

    s.checks(CARD, 1, &[f("src/a.rs", 1, "fmt", "diff")]);
    let ov_back = place(&s.state, CARD, Some(100), &timeline_outside(&s), s.ctx()).overview.unwrap();
    assert_eq!(overview_labels(&ov_back), vec!["Spec", "Implementation"]);

    s.built(CARD, "h2", "base1");
    s.checks(CARD, 0, &[]);
    s.candidate(CARD);
    s.round_asked(CARD);
    s.round_ends(CARD, &[], &[f("src/a.rs", 3, "Bug 1", "p1")]);
    s.proofs_copied();
    s.suite(CARD, 0);
    s.imported(CARD);
    s.built(CARD, "h3", "base1");
    s.checks(CARD, 0, &[]);
    s.candidate(CARD);

    let ov_unasked = place(&s.state, CARD, Some(100), &timeline_outside(&s), s.ctx()).overview.unwrap();
    assert_eq!(
        overview_labels(&ov_unasked),
        vec!["Spec", "Implementation", "Verify · Round 1", "Fix", "Verify · Round 2"]
    );

    // Stopping and resuming while R2 is unasked must not shift R2's start.
    s.operator(json!({"stop": {"card": CARD}})).unwrap();
    s.operator(json!({"resume": {"card": CARD}})).unwrap();
    let ov_paused = place(&s.state, CARD, Some(100), &timeline_outside(&s), s.ctx()).overview.unwrap();
    assert_eq!(ov_paused.stages[4].start_ms, ov_unasked.stages[4].start_ms);

    s.operator(json!({"close": {"card": CARD, "why": "redo"}})).unwrap();
    for id in s.open_jobs(|p| matches!(p, Purpose::Bundle { .. })) {
        s.end_job(&id, json!({"branch": CARD, "bundle": false, "head": null, "clean": true, "dirty": []}));
    }
    s.settle_actions();
    s.operator(json!({"start": {"card": CARD, "difficulty": "3.5"}})).unwrap();
    s.settle_actions();
    let ov_restart = place(&s.state, CARD, Some(100), &timeline_outside(&s), s.ctx()).overview.unwrap();
    assert_eq!(overview_labels(&ov_restart), vec!["Spec"]);
}

#[test]
fn overview_keeps_passed_pr_review_round_when_closed() {
    use mork_types::card::{Card, Mode};
    use mork_types::review::{Review, Round, Verdict};
    use mork_types::view::OverviewStageAt;
    use mork_types::{CardId, Sha};

    let mut s = Sim::new();
    let id = CardId::new("pr-web-9");
    let mut card = Card::new(id.clone(), "web", "PR 9", Mode::Review, 1, 200);
    card.stage = Stage::Review;
    card.pr = Some(9);
    card.first_seq = 1;
    card.review = Some(Box::new(Review {
        rounds: vec![Round {
            size: None,
            test_changes: Default::default(),
            n: 1,
            head: None,
            commit: Sha::new("aaa"),
            base: Sha::new("bbb"),
            files: Default::default(),
            carried: Default::default(),
            asked: Some(10),
            verdict: Some(Verdict::Passed),
            proofs: None,
            submitted: None,
            named: Vec::new(),
            reviewers: Default::default(),
        }],
        ..Review::default()
    }));
    s.state.cards.insert(id.clone(), card);
    s.operator(json!({"close": {"card": id, "why": "Review finished"}})).unwrap();
    assert_eq!(s.stage(id.as_str()), Stage::Closed);

    let overview = place(&s.state, id.as_str(), None, &Outside::default(), s.ctx()).overview.unwrap();
    assert_eq!(overview_labels(&overview), ["Review · Round 1"]);
    assert_eq!(overview.stages[0].at, OverviewStageAt::Passed);
}

#[test]
fn overview_keeps_passed_verify_round_when_closed_at_ready() {
    use mork_types::view::OverviewStageAt;

    let mut s = Sim::new();
    s.through_brief(CARD, "web");
    s.built(CARD, "h1", "base1");
    s.checks(CARD, 0, &[]);
    s.candidate(CARD);
    s.round_asked(CARD);
    s.round_ends(CARD, &[], &[]);

    let card = s.state.cards.get_mut(CARD).unwrap();
    card.stage = Stage::Ready;
    card.landing = None;
    s.journal.push((s.now, "card.stage".into(), Some(CARD.into()), json!({"stage": "ready"})));
    s.operator(json!({"close": {"card": CARD, "why": "No longer needed"}})).unwrap();
    assert_eq!(s.stage(CARD), Stage::Closed);

    let overview = place(&s.state, CARD, None, &timeline_outside(&s), s.ctx()).overview.unwrap();
    assert_eq!(overview_labels(&overview), ["Spec", "Implementation", "Verify · Round 1"]);
    assert_eq!(overview.stages.last().unwrap().at, OverviewStageAt::Passed);
}

#[test]
fn overview_pause_in_land_and_reopened_standalone_review_drop_prior_rounds() {
    use mork_types::card::{Card, Mode};
    use mork_types::review::{Review, Round, Verdict};
    use mork_types::{CardId, Sha};

    let mut s = Sim::new();
    s.through_brief(CARD, "web");
    s.built(CARD, "h1", "base1");
    s.checks(CARD, 0, &[]);
    s.candidate(CARD);
    s.round_asked(CARD);
    s.round_ends(CARD, &[], &[]);
    s.suite(CARD, 0);
    s.operator(json!({"stop": {"card": CARD}})).unwrap();
    s.operator(json!({"resume": {"card": CARD}})).unwrap();
    let ov_land = place(&s.state, CARD, Some(100), &timeline_outside(&s), s.ctx()).overview.unwrap();
    assert_eq!(overview_labels(&ov_land), vec!["Spec", "Implementation", "Verify · Round 1", "Land"]);

    // A reopened standalone review card carrying run 1's finished round must not show R1 as run 2's milestone.
    let rc_id = CardId::new("pr-web-9");
    let mut rc = Card::new(rc_id.clone(), "web", "PR 9", Mode::Review, 2, 200);
    rc.stage = Stage::Review;
    rc.first_seq = 50;
    rc.review = Some(Box::new(Review {
        rounds: vec![Round {
            size: None,
            test_changes: Default::default(),
            n: 1,
            head: None,
            commit: Sha::new("aaa"),
            base: Sha::new("bbb"),
            files: Default::default(),
            carried: Default::default(),
            asked: Some(10),
            verdict: Some(Verdict::Passed),
            proofs: None,
            submitted: None,
            named: Vec::new(),
            reviewers: Default::default(),
        }],
        ..Review::default()
    }));
    s.state.cards.insert(rc_id.clone(), rc);
    let ov_pr = place(&s.state, rc_id.as_str(), Some(100), &Outside::default(), s.ctx()).overview.unwrap();
    assert_eq!(overview_labels(&ov_pr), vec!["Review"]);
}

#[test]
fn verify_step_names_the_orchestrator_when_triage_is_given() {
    let mut s = Sim::new();
    to_failed_round(&mut s, 0, &[f("src/a.rs", 3, "Race condition", "proof text")]);
    let pv = place(&s.state, CARD, None, &Outside::default(), s.ctx());
    let verify = &pv.card.as_ref().unwrap().pipeline[2];
    assert_eq!(verify.sub.as_deref(), Some("stalemate · 1 finding waits for orchestrator"));
}

#[test]
fn overview_live_rows_keep_the_run_through_triage_and_show_the_builder_fixing() {
    let mut s = Sim::new();
    to_failed_round(&mut s, 1, &[f("src/a.rs", 3, "Race condition", "proof text")]);
    let live = |s: &Sim| -> Vec<(String, String)> {
        let pv = place(&s.state, CARD, None, &timeline_outside(s), s.ctx());
        pv.overview.unwrap().live.into_iter().map(|r| (r.name, r.words)).collect()
    };
    let rows = live(&s);
    assert_eq!(rows[..2], [("Checks".into(), "passed".into()), ("Suite".into(), "failed".into())], "{rows:?}");

    s.operator(json!({"triage": {"card": CARD, "fix": ["1"]}})).unwrap();
    s.imported(CARD);
    s.turn_started(&format!("{CARD}/builder"));
    assert_eq!(live(&s).iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), vec!["builder"]);
}

#[test]
fn suite_row_counts_a_resumed_phases_newest_attempt_alone() {
    let mut s = Sim::new();
    s.through_brief(CARD, "web");
    s.built(CARD, "h1", "base1");
    s.checks(CARD, 0, &[]);
    s.candidate(CARD);
    let suite = |p: &Purpose| matches!(p, Purpose::TrainRun { checks: false, .. });
    let first = s.open_jobs(suite)[0].clone();
    s.apply(Event::JobRunning { id: first.clone() });
    s.apply(Event::JobEnded { id: first.clone(), end: JobEnd::Cut { session: SessionSeen::default() } });
    s.settle_actions();
    s.operator(json!({"resume": {"card": CARD}})).unwrap();
    s.settle_actions();
    s.candidate(CARD);
    let retry = s.open_jobs(suite)[0].clone();
    assert_ne!(first, retry);
    let mut o = timeline_outside(&s);
    o.suites.insert(first, SuiteProgress { passed: 30, total: Some(100), ..SuiteProgress::default() });
    o.suites.insert(retry, SuiteProgress { passed: 2, total: Some(100), ..SuiteProgress::default() });
    let pv = place(&s.state, CARD, None, &o, s.ctx());
    let row = pv.overview.unwrap().live.into_iter().find(|r| r.name == "Suite").unwrap();
    assert_eq!(row.progress.map(|p| (p.passed, p.total)), Some((2, Some(100))), "{}", row.words);
}

#[test]
fn board_live_row_progress_tracks_steps_plan_suite_and_triage() {
    let progress_of = |s: &Sim, outside: &Outside| -> u8 {
        let sc = screen(&s.state, outside, s.ctx());
        let board = sc.boards.iter().find(|b| b.project.as_str() == "web").unwrap();
        board.live.cards.iter().find(|r| r.id.as_str() == CARD).unwrap().live.as_ref().unwrap().progress
    };

    let mut s = Sim::new();
    s.board(CARD, "web");
    s.operator(json!({"start": {"card": CARD, "difficulty": "3.5"}})).unwrap();
    s.settle_actions();
    assert_eq!(progress_of(&s, &Outside::default()), 0, "Spec has no within-step progress");

    let mut s = Sim::new();
    s.through_approval(CARD, "web");
    assert_eq!(progress_of(&s, &Outside::default()), 25, "Build without plan starts at 25%");

    let builder = Sender::Agent(format!("{CARD}/builder").into());
    s.cmd(
        builder.clone(),
        json!({"plan": {"card": CARD, "deliverable": "Implementation", "tasks": "t1\nt2\nt3\nt4\nt5\nt6\nt7\nt8"}}),
    )
    .unwrap();
    s.cmd(builder, json!({"plan.task": {"card": CARD, "deliverable": "Implementation", "task": "4"}})).unwrap();
    assert_eq!(progress_of(&s, &Outside::default()), 34, "Build 3/8 done = floor(100 * 1.375 / 4)");

    s.built(CARD, "h1", "base1");
    assert_eq!(progress_of(&s, &Outside::default()), 50, "Verify checks before suite starts");

    s.checks(CARD, 0, &[]);
    s.candidate(CARD);
    let suite_job = s.open_jobs(|p| matches!(p, Purpose::TrainRun { checks: false, .. }))[0].clone();
    let mut running = Outside::default();
    running.suites.insert(
        suite_job.clone(),
        SuiteProgress { passed: 30, failed: 20, total: Some(100), ..SuiteProgress::default() },
    );
    assert_eq!(progress_of(&s, &running), 62, "Verify suite 50/100 = floor(100 * 2.5 / 4)");

    let mut clamped = Outside::default();
    clamped.suites.insert(suite_job, SuiteProgress { passed: 120, total: Some(100), ..SuiteProgress::default() });
    assert_eq!(progress_of(&s, &clamped), 75, "Verify suite clamps to 100% of Verify step");

    let mut s_triage = Sim::new();
    to_failed_round(&mut s_triage, 0, &[f("src/a.rs", 3, "Bug", "p1")]);
    assert_eq!(progress_of(&s_triage, &Outside::default()), 75, "Failed round waiting for triage counts suite ended");
}

#[test]
fn build_rows_and_board_share_completed_task_counts_for_verified_fixes_and_legacy_plans() {
    let mut s = Sim::new();
    s.through_brief(CARD, "web");
    let mut verified = s.card(CARD).plan.unwrap().deliverables.remove(0);
    verified.approved.as_mut().unwrap().verified = Some(common::sha("h1"));
    verified.tasks = vec!["Second screen".into()];
    let legacy = json!({"current":1,"deliverables":[
        {"name":"First","tasks":["A","B"],"current":0},{"name":"Second","tasks":["C","D"],"current":1}
    ]});
    let mut plan: mork_types::plan::Plan = serde_json::from_value(legacy).unwrap();
    s.state.cards.get_mut(CARD).unwrap().plan = Some(plan.clone());
    assert_build_counts(&s, &[2, 1], "Build 3/4");
    plan.deliverables[1] = verified.clone();
    verified.approved.as_mut().unwrap().verified = None;
    verified.current = 1;
    verified.tasks = vec!["Fix".into(), "Test".into()];
    plan.current = 0;
    plan.deliverables[0] = verified;
    s.state.cards.get_mut(CARD).unwrap().plan = Some(plan);
    assert_build_counts(&s, &[1, 1], "Build 2/3");
}

fn assert_build_counts(s: &Sim, done: &[usize], stage: &str) {
    let outside = Outside::default();
    let plan = place(&s.state, CARD, None, &outside, s.ctx()).plan.unwrap();
    assert_eq!(plan.deliverables.iter().map(|d| d.done).collect::<Vec<_>>(), done);
    let sc = screen(&s.state, &outside, s.ctx());
    let board = sc.boards.iter().find(|b| b.project.as_str() == "web").unwrap();
    let live = board.live.cards.iter().find(|r| r.id.as_str() == CARD).unwrap().live.as_ref().unwrap();
    assert_eq!(live.stage, stage);
}

#[test]
fn triage_deduplicates_finding_numbers_across_verdict_items_and_views() {
    use mork_types::review::TriageItem;

    let mut s = Sim::new();
    s.through_brief(CARD, "web");
    failed_round(&mut s, "h1", &[f("src/a.rs", 3, "[reviewer-1] First bug", "p1")]);
    s.suite(CARD, 0);
    let rc = s.review_card(CARD);
    s.imported(CARD);

    s.built(CARD, "h2", "base1");
    s.checks(CARD, 0, &[]);
    s.candidate(CARD);
    s.round_asked(CARD);
    s.round_ends(
        CARD,
        &[],
        &[
            f("src/a.rs", 5, "[reviewer-1] #1 Updated first", "p1-keep"),
            f("src/a.rs", 8, "[reviewer-2] #1 Duplicate number", "p1-drop"),
            f("src/c.rs", 7, "[reviewer-1] New duplicate summary", "p3-keep"),
            f("src/c.rs", 7, "[reviewer-2] New duplicate summary", "p3-drop"),
        ],
    );
    s.proofs_copied();
    s.suite(CARD, 0);

    let rev = s.card(&rc).review.unwrap();
    assert_eq!(rev.rounds.last().unwrap().named, vec![1, 2]);
    assert_eq!(s.card(&rc).findings.len(), 2);
    assert_eq!((rev.raised[0].summary.as_str(), rev.raised[0].proof.as_str()), ("Updated first", "p1-keep"));

    let pending = s.card(CARD).triage.unwrap();
    assert_eq!(pending.items, vec![TriageItem { pos: 1, n: 1 }, TriageItem { pos: 3, n: 2 }]);
    assert_deduplicated_views(&s, &rc);

    let ans = s.operator(json!({"triage": {"card": CARD, "fix": ["1", "2"]}})).unwrap();
    assert_eq!(ans["triage"]["fix"], json!([1, 2]));
    s.imported(CARD);
    let fix_req = s.engine_to(CARD, "builder").pop().unwrap().text;
    assert!(fix_req.contains("1. (#1) [fix]") && fix_req.contains("3. (#2) [fix]"), "{fix_req}");
}

fn assert_deduplicated_views(s: &Sim, rc: &str) {
    use mork_types::review::TriageItem;

    let mut dup = s.state.clone();
    dup.cards.get_mut(CARD).unwrap().triage.as_mut().unwrap().items.push(TriageItem { pos: 5, n: 1 });
    dup.cards.get_mut(rc).unwrap().review.as_deref_mut().unwrap().rounds.last_mut().unwrap().named = vec![1, 2, 1];

    let pv = place(&dup, CARD, None, &Outside::default(), s.ctx());
    let triage_ns: Vec<u32> = pv.triage.unwrap().findings.iter().map(|x| x.n).collect();
    assert_eq!(triage_ns, vec![1, 2]);

    let r2 = pv.overview.unwrap().stages.into_iter().find_map(|st| st.round.filter(|r| r.n == 2)).unwrap();
    let round_ns: Vec<u32> = r2.findings.iter().map(|x| x.n).collect();
    assert_eq!(round_ns, vec![1, 2]);
}

#[test]
fn reopen_brief_withdraws_unsent_pending_triage_findings_and_unblocks_next_review() {
    use mork_types::AgentKey;
    use mork_types::review::Verdict;

    let mut s = Sim::new();
    s.through_brief(CARD, "web");
    s.built(CARD, "h1", "base1");
    s.checks(CARD, 0, &[]);
    s.candidate(CARD);
    s.round_asked(CARD);
    let rc = s.review_card(CARD);
    s.turn_sending(
        &format!("{rc}/foreman"),
        &[json!({"spawn": {"card": rc, "role": "reviewer", "topic": "correctness", "task": "Check", "difficulty": "correctness=3.5"}})],
        reply("working", "Spawned"),
    );
    s.turn(&format!("{rc}/reviewer-1"), reply("review-pass", "Checked"));
    s.round_ends(CARD, &[], &[f("src/a.rs", 3, "[reviewer-1] Sent bug", "p1")]);
    s.proofs_copied();
    s.suite(CARD, 0);
    s.imported(CARD);
    let stalled =
        [f("src/a.rs", 3, "[reviewer-1] #1 Sent bug", "p1"), f("src/b.rs", 9, "[reviewer-1] Unsent bug", "p2")];
    failed_round(&mut s, "h2", &stalled);
    s.suite(CARD, 0);
    assert!(s.card(CARD).triage.is_some());

    s.operator(json!({"brief": {"card": CARD, "words": "Change approach"}})).unwrap();
    s.settle_actions();
    assert!(s.card(CARD).triage.is_none());
    let rev = s.card(&rc).review.unwrap();
    assert_eq!(rev.open_findings().count(), 1, "the finding its builder already holds stays open");
    assert!(rev.raised[1].resolved && rev.raised[1].withdrawn);
    assert!(s.journal.iter().any(|(_, k, _, d)| k == "review.findings.withdrawn" && d["findings"] == json!([2])));
    assert!(s.state.agents[&AgentKey::new(format!("{rc}/reviewer-1"))].retiring.is_none());

    let mut recap = reply("brief-ready", "New plan");
    recap["hand"]["message"] = json!("- where: src\n---\nNew plan.");
    s.recap(CARD, recap);
    s.settle_actions();
    s.operator(json!({"resolve": {"card": rc, "n": 1}})).unwrap();
    s.built(CARD, "h3", "base1");
    s.checks(CARD, 0, &[]);
    s.candidate(CARD);
    s.round_asked(CARD);
    s.round_ends(CARD, &[], &[]);
    assert_eq!(s.card(&rc).review.unwrap().rounds.last().unwrap().verdict, Some(Verdict::Passed));
}

fn start_visual_approved(sv: &mut Sim) {
    sv.config.mork.vite = Some("vite".into());
    sv.board(CARD, "web");
    let start = json!({"card": CARD, "visual": true, "difficulty": "3.5"});
    sv.operator(json!({"start": start})).unwrap();
    sv.settle_actions();
    let clone = sv.open_jobs(|p| matches!(p, Purpose::Clone { card: c, .. } if c.as_str() == CARD))[0].clone();
    sv.end_job(&clone, json!({}));
    sv.settle_actions();
    let mut offer = reply("brief-ready", "Plan and mock");
    offer["hand"]["message"] = json!("- where: src\n---\nVisual plan.");
    sv.recap(CARD, offer);
    sv.operator(json!({"approve": {"card": CARD}})).unwrap();
    sv.settle_actions();
}

#[test]
fn overview_reopening_mock_during_fix_moves_builder_back_to_build() {
    use mork_types::view::{OverviewStageAt, OverviewStageKind};

    let mut s = Sim::new();
    start_visual_approved(&mut s);
    s.built(CARD, "h1", "base1");
    s.checks(CARD, 0, &[]);
    s.candidate(CARD);
    s.round_asked(CARD);
    s.round_ends(CARD, &[], &[]);
    s.suite(CARD, 1);
    let before = place(&s.state, CARD, None, &timeline_outside(&s), s.ctx()).overview.unwrap();
    let fix = before.stages.last().unwrap();
    assert_eq!((fix.kind, fix.at), (OverviewStageKind::Fix, OverviewStageAt::Current));

    s.operator(json!({"mock": {"card": CARD}})).unwrap();
    let after = place(&s.state, CARD, None, &timeline_outside(&s), s.ctx()).overview.unwrap();
    let active: Vec<_> = after.stages.iter().filter(|stage| stage.at == OverviewStageAt::Current).collect();
    assert_eq!(active.len(), 1);
    assert_eq!(active[0].kind, OverviewStageKind::Build);
    let past_fix = &after.stages[before.stages.len() - 1];
    assert_eq!((past_fix.kind, past_fix.at), (OverviewStageKind::Fix, OverviewStageAt::Passed));
    assert_eq!(past_fix.start_ms, fix.start_ms);
    assert_eq!(past_fix.end_ms, Some(active[0].start_ms));
}

fn verify_reopened_mock_next_round(sv: &mut Sim, vrc: &str) {
    use mork_types::AgentKey;
    use mork_types::review::Verdict;

    sv.turn(&format!("{CARD}/builder"), reply("brief-ready", "Updated mock"));
    sv.operator(json!({"approve": {"card": CARD}})).unwrap();
    sv.settle_actions();
    sv.built(CARD, "h3", "base1");
    sv.checks(CARD, 0, &[]);
    sv.candidate(CARD);
    sv.round_asked(CARD);

    // Already-sent #1 still blocks premature pass, while withdrawn #2 does not.
    sv.round_ends(CARD, &[], &[]);
    assert!(sv.journal.iter().any(|(_, k, _, d)| k == "review.premature" && d["open"] == json!([1])));

    sv.turn_sending(
        &format!("{vrc}/foreman"),
        &[json!({"say": {"place": vrc, "to": "reviewer-1", "text": "Verify #1", "kind": "request"}})],
        reply("working", "Tasked"),
    );
    let r1 = format!("{vrc}/reviewer-1");
    let r1_job = sv.turn_started(&r1);
    sv.cmd(Sender::Agent(AgentKey::new(&r1)), json!({"resolve": {"card": vrc, "n": 1}})).unwrap();
    sv.apply(Event::JobEnded {
        id: r1_job,
        end: JobEnd::Finished { reply: Ok(reply("review-pass", "Verified #1")), session: SessionSeen::default() },
    });
    sv.round_ends(CARD, &[], &[]);
    assert_eq!(sv.card(vrc).review.unwrap().rounds.last().unwrap().verdict, Some(Verdict::Passed));
}

#[test]
fn reopen_mock_withdraws_unsent_pending_triage_findings_and_keeps_sent_ones() {
    use mork_types::AgentKey;

    let mut sv = Sim::new();
    start_visual_approved(&mut sv);

    sv.built(CARD, "h1", "base1");
    sv.checks(CARD, 0, &[]);
    sv.candidate(CARD);
    sv.round_asked(CARD);
    let vrc = sv.review_card(CARD);
    sv.turn_sending(
        &format!("{vrc}/foreman"),
        &[
            json!({"spawn": {"card": vrc, "role": "reviewer", "topic": "correctness", "task": "Check", "difficulty": "correctness=3.5"}}),
            json!({"spawn": {"card": vrc, "role": "reviewer", "topic": "design", "task": "Check", "difficulty": "correctness=3.5"}}),
        ],
        reply("working", "Spawned"),
    );
    sv.turn(&format!("{vrc}/reviewer-1"), reply("review-pass", "Checked"));
    sv.turn(&format!("{vrc}/reviewer-2"), reply("review-pass", "Checked"));
    sv.round_ends(CARD, &[], &[f("src/a.rs", 3, "[reviewer-1] Sent round-1 bug", "p1")]);
    sv.proofs_copied();
    sv.suite(CARD, 0);
    assert!(sv.card(CARD).triage.is_none(), "round 1 dispatches directly");
    let overview = place(&sv.state, CARD, Some(100), &timeline_outside(&sv), sv.ctx()).overview.unwrap();
    assert!(overview_labels(&overview).ends_with(&["Verify · Round 1", "Fix"]));
    assert_eq!(overview.stages.last().unwrap().at, mork_types::view::OverviewStageAt::Current);
    sv.imported(CARD);

    sv.built(CARD, "h2", "base1");
    sv.checks(CARD, 0, &[]);
    sv.candidate(CARD);
    sv.round_asked(CARD);
    sv.round_ends(
        CARD,
        &[],
        &[
            f("src/a.rs", 3, "[reviewer-1] #1 Sent round-1 bug", "p1"),
            f("src/b.rs", 9, "[reviewer-2] Unsent mock bug", "p2"),
        ],
    );
    sv.proofs_copied();
    sv.suite(CARD, 0);
    assert_eq!(sv.card(CARD).triage.as_ref().map(|t| t.stalemate), Some(true));

    sv.operator(json!({"mock": {"card": CARD}})).unwrap();
    sv.settle_actions();
    assert!(sv.card(CARD).triage.is_none());
    let overview = place(&sv.state, CARD, Some(100), &timeline_outside(&sv), sv.ctx()).overview.unwrap();
    let stages = overview_labels(&overview);
    assert_eq!(stages.iter().filter(|label| **label == "Fix").count(), 1);
    assert!(stages.ends_with(&["Verify · Round 2", "Build"]), "{stages:?}");
    let vrev = sv.card(&vrc).review.unwrap();
    assert!(!vrev.raised[0].resolved && !vrev.raised[0].withdrawn, "already-sent finding #1 stays open");
    assert!(vrev.raised[1].resolved && vrev.raised[1].withdrawn, "unsent triage finding #2 is withdrawn");
    assert!(sv.journal.iter().any(|(_, k, _, d)| k == "review.findings.withdrawn" && d["findings"] == json!([2])));
    assert!(sv.state.agents.contains_key(&AgentKey::new(format!("{vrc}/reviewer-1"))));
    assert!(sv.state.agents[&AgentKey::new(format!("{vrc}/reviewer-2"))].retiring.is_none());

    verify_reopened_mock_next_round(&mut sv, &vrc);
}

#[test]
fn pending_proofs_stores_positions_only_when_duplicates_compacted_named() {
    use mork_types::review::{Proofs, TriageItem};

    let mut s = Sim::new();
    s.through_brief(CARD, "web");
    s.built(CARD, "h1", "base1");
    s.checks(CARD, 0, &[]);
    s.candidate(CARD);
    s.round_asked(CARD);
    s.round_ends(
        CARD,
        &[],
        &[f("src/a.rs", 3, "[reviewer-1] First bug", "p1"), f("src/b.rs", 9, "[reviewer-2] Second bug", "p2")],
    );
    let rc = s.review_card(CARD);
    let r1_proofs = s.card(&rc).review.unwrap().rounds[0].proofs.clone();
    assert_eq!(r1_proofs, Some(Proofs::Pending { said: String::new(), named: Vec::new() }));
    assert_eq!(serde_json::to_value(&r1_proofs).unwrap(), json!({"pending": {"said": ""}}));

    s.intents.clear();
    s.apply(Event::Started);
    s.proofs_copied();
    s.suite(CARD, 0);
    assert!(s.card(CARD).triage.is_none(), "round 1 dispatches directly");
    s.imported(CARD);

    s.built(CARD, "h2", "base1");
    s.checks(CARD, 0, &[]);
    s.candidate(CARD);
    s.round_asked(CARD);
    s.round_ends(
        CARD,
        &[],
        &[
            f("src/a.rs", 5, "[reviewer-1] #1 First", "p1"),
            f("src/a.rs", 8, "[reviewer-2] #1 Repeat", "p1b"),
            f("src/b.rs", 9, "[reviewer-2] #2 Second again", "p2b"),
            f("src/c.rs", 4, "[reviewer-1] Third", "p3"),
        ],
    );
    let r2_proofs = s.card(&rc).review.unwrap().rounds[1].proofs.clone();
    assert_eq!(r2_proofs, Some(Proofs::Pending { said: String::new(), named: vec![1, 1, 2, 3] }));
    s.proofs_copied();
    s.suite(CARD, 0);
    let items = [TriageItem { pos: 1, n: 1 }, TriageItem { pos: 3, n: 2 }, TriageItem { pos: 4, n: 3 }];
    assert_eq!(s.card(CARD).triage.unwrap().items, items);
}

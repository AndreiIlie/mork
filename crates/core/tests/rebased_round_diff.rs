// fac-628: later review rounds with a moved base direct reviewers to `refs/rounds/<n>-on-base`
// without the merged base, name any projection conflicts, and fall back when projection failed.

// why: test code: panicking on an unexpected answer fails the test.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::{Sim, sha};
use mork_types::state::MessageKind;
use mork_types::work::Purpose;
use serde_json::{Value, json};

const CARD: &str = "web-1";

fn round_request(s: &Sim, card: &str) -> String {
    let rc = s.review_card(card);
    s.engine_to(&rc, "foreman")
        .into_iter()
        .rfind(|m| m.kind == MessageKind::Request)
        .map(|m| m.text.clone())
        .unwrap_or_default()
}

fn finish_round_one_and_move_base(s: &mut Sim) {
    s.through_brief(CARD, "web");
    s.built(CARD, "h1", "base1");
    s.checks(CARD, 0, &[]);
    s.candidate(CARD);
    s.round_asked(CARD);
    let finding = json!({"file": "src/a.rs", "line": 3, "summary": "bug", "proof": "proof"});
    s.round_ends(CARD, &[], &[finding]);
    s.proofs_copied();
    s.suite(CARD, 0);
    s.operator(json!({"triage": {"card": CARD, "fix": ["1"]}})).unwrap();
    s.settle_actions();
    s.imported(CARD);
    s.tip = "base2";
    s.built(CARD, "h2", "base2");
    s.checks(CARD, 0, &[]);
    s.candidate(CARD);
    s.suite(CARD, 0);
}

fn end_review_clone(s: &mut Sim, result: Value) {
    let rc = s.review_card(CARD);
    let ids = s.open_jobs(|p| matches!(p, Purpose::Clone { card, .. } if card.as_str() == rc));
    assert_eq!(ids.len(), 1);
    s.end_job(&ids[0], result);
    s.settle_actions();
}

#[test]
fn moved_base_clean_projection_names_on_base_ref() {
    let mut s = Sim::new();
    finish_round_one_and_move_base(&mut s);
    end_review_clone(&mut s, json!({"rebased": {"status": "projected", "conflicted": false, "conflicts": []}}));

    let text = round_request(&s, CARD);
    let (b1, b2, h2) = (sha("base1"), sha("base2"), sha("h2"));
    assert!(text.contains(&format!("git diff refs/rounds/1-on-base {h2}")), "{text}");
    assert!(text.contains(&format!("git diff {b1} {b2}")), "{text}");
    assert!(!text.contains(&format!("git diff refs/rounds/1 {h2}")), "{text}");
    assert!(!text.contains("conflicted in:") && !text.contains("reported conflicts"), "{text}");
}

#[test]
fn moved_base_conflicted_projection_lists_conflicts() {
    let mut s = Sim::new();
    finish_round_one_and_move_base(&mut s);
    end_review_clone(
        &mut s,
        json!({"rebased": {"status": "projected", "conflicted": true, "conflicts": ["src/a.rs", "src/b.rs"]}}),
    );

    let text = round_request(&s, CARD);
    assert!(text.contains(&format!("git diff refs/rounds/1-on-base {}", sha("h2"))), "{text}");
    assert!(text.contains("conflicted in: src/a.rs, src/b.rs"), "{text}");
}

#[test]
fn moved_base_conflicted_projection_without_paths_warns() {
    let mut s = Sim::new();
    finish_round_one_and_move_base(&mut s);
    end_review_clone(&mut s, json!({"rebased": {"status": "projected", "conflicted": true, "conflicts": []}}));

    let text = round_request(&s, CARD);
    assert!(text.contains(&format!("git diff refs/rounds/1-on-base {}", sha("h2"))), "{text}");
    assert!(text.contains("reported conflicts with no listed file paths"), "{text}");
}

#[test]
fn moved_base_projection_labels_files_changed_only_through_the_merge() {
    let mut s = Sim::new();
    s.through_brief(CARD, "web");
    s.built(CARD, "h1", "base1");
    s.checks(CARD, 0, &[]);
    s.candidate(CARD);
    s.round_asked(CARD);
    let finding = json!({"file": "src/a.rs", "line": 3, "summary": "bug", "proof": "proof"});
    s.round_ends(CARD, &[], &[finding]);
    s.proofs_copied();
    s.suite(CARD, 0);
    s.operator(json!({"triage": {"card": CARD, "fix": ["1"]}})).unwrap();
    s.settle_actions();
    s.imported(CARD);
    s.tip = "base2";
    s.turn(&format!("{CARD}/builder"), common::reply("built", "Built"));
    s.take(CARD, "h2", "base2", &["src/a.rs", "src/b.rs"]);
    s.checks(CARD, 0, &[]);
    s.candidate(CARD);
    s.suite(CARD, 0);
    let rebased = json!({"status": "projected", "conflicts": [], "merged_only": ["src/a.rs", "src/unlisted.rs"]});
    end_review_clone(&mut s, json!({"rebased": rebased}));

    let text = round_request(&s, CARD);
    assert!(text.contains("\n- src/a.rs (changed only through the base merge)"), "{text}");
    assert!(text.contains("\n- src/b.rs") && !text.contains("src/b.rs (changed"), "{text}");
    assert!(!text.contains("leaving out files changed only by merging the base"), "{text}");
    assert_eq!(text.matches("changed only through the base merge").count(), 1, "{text}");
    assert!(!text.contains("src/unlisted.rs"), "{text}");
}

#[test]
fn moved_base_unmerged_candidate_uses_round_ref() {
    let mut s = Sim::new();
    finish_round_one_and_move_base(&mut s);
    end_review_clone(&mut s, json!({"rebased": {"status": "unmerged"}}));

    let text = round_request(&s, CARD);
    let (b1, b2, h2) = (sha("base1"), sha("base2"), sha("h2"));
    assert!(text.contains(&format!("Commit `{h2}` does not contain base `{b2}`")), "{text}");
    assert!(text.contains(&format!("git diff refs/rounds/1 {h2}")), "{text}");
    assert!(text.contains(&format!("git diff {b1} {b2}")), "{text}");
    assert!(!text.contains("-on-base"), "{text}");
}

#[test]
fn moved_base_missing_projection_falls_back() {
    let mut s = Sim::new();
    finish_round_one_and_move_base(&mut s);
    end_review_clone(&mut s, json!({}));

    let text = round_request(&s, CARD);
    let (b1, b2, h2) = (sha("base1"), sha("base2"), sha("h2"));
    assert!(text.contains("did not produce a ref"), "{text}");
    assert!(text.contains(&format!("git diff refs/rounds/1 {h2}")), "{text}");
    assert!(text.contains(&format!("git diff {b1} {b2}")), "{text}");
    assert!(text.contains(&format!("git diff {b2} {h2}")), "{text}");
    assert!(!text.contains("-on-base"), "{text}");
}

#[test]
fn moved_base_projection_survives_install() {
    let mut s = Sim::new();
    s.through_brief(CARD, "web");
    s.config.projects.get_mut("web").unwrap().install = Some("npm ci".into());
    s.built(CARD, "h1", "base1");
    s.checks(CARD, 0, &[]);
    s.candidate(CARD);
    end_review_clone(&mut s, json!({}));
    let rc = s.review_card(CARD);
    let inst1 = s.open_jobs(|p| matches!(p, Purpose::Install { card, .. } if card.as_str() == rc));
    assert_eq!(inst1.len(), 1);
    s.end_job(&inst1[0], json!({}));
    let finding = json!({"file": "src/a.rs", "line": 3, "summary": "bug", "proof": "proof"});
    s.round_ends(CARD, &[], &[finding]);
    s.proofs_copied();
    s.suite(CARD, 0);
    s.operator(json!({"triage": {"card": CARD, "fix": ["1"]}})).unwrap();
    s.settle_actions();
    s.imported(CARD);
    s.tip = "base2";
    s.built(CARD, "h2", "base2");
    s.checks(CARD, 0, &[]);
    s.candidate(CARD);
    s.suite(CARD, 0);

    end_review_clone(
        &mut s,
        json!({"rebased": {"status": "projected", "conflicted": true, "conflicts": ["src/a.rs"]}}),
    );
    let inst2 = s.open_jobs(|p| matches!(p, Purpose::Install { card, .. } if card.as_str() == rc));
    assert_eq!(inst2.len(), 1);
    s.end_job(&inst2[0], json!({}));
    s.settle_actions();

    let text = round_request(&s, CARD);
    assert!(text.contains(&format!("git diff refs/rounds/1-on-base {}", sha("h2"))), "{text}");
    assert!(text.contains("conflicted in: src/a.rs"), "{text}");
}

#[test]
fn stale_join_wakeup_is_suppressed_once_submitted_head_contains_tip_in_verification() {
    let mut s = Sim::new();
    s.through_brief(CARD, "web");
    s.built(CARD, "h1", "base1");
    s.checks(CARD, 0, &[]);
    s.candidate(CARD);
    s.round_asked(CARD);
    let finding = json!({"file": "src/a.rs", "line": 3, "summary": "bug", "proof": "proof"});
    s.round_ends(CARD, &[], &[finding]);
    s.proofs_copied();
    s.suite(CARD, 0);
    s.operator(json!({"triage": {"card": CARD, "fix": ["1"]}})).unwrap();
    s.settle_actions();
    s.imported(CARD);

    // Submit h2 with fork=base2 and enter verification (Stage::Merging).
    s.tip = "base2";
    s.built(CARD, "h2", "base2");
    s.checks(CARD, 0, &[]);
    assert_eq!(s.stage(CARD), mork_types::card::Stage::Merging);

    // An in-flight join import for base2 finishing during verification suppresses Join the base and clears join.
    let import_id = mork_types::JobId::new("in-flight-import");
    let mut import_job = s.state.jobs.values().next().unwrap().clone();
    import_job.id = import_id.clone();
    import_job.kind = mork_types::job::JobKind::Bundle;
    import_job.owner = mork_types::AgentKey::new("engine");
    import_job.settled = None;
    import_job.settled_ms = None;
    import_job.stop_requested = false;
    import_job.detached = false;
    import_job.purpose = Some(Purpose::Bundle {
        card: mork_types::CardId::new(CARD),
        base_in: Some(sha("base2")),
        recover: None,
        refresh: None,
        writer: None,
    });
    s.state.jobs.insert(import_id.clone(), import_job);
    s.state.cards.get_mut(CARD).unwrap().join = Some(mork_types::card::Join {
        why: "peer merged".into(),
        base: "master".into(),
        tip: sha("base2"),
        asked_of: Some(sha("h1")),
        waiting: true,
    });
    s.state.owed_work.retain(|_, w| !matches!(w, Purpose::Bundle { refresh: Some(_), .. }));
    let before = s.engine_to(CARD, "builder").len();
    s.end_job(&import_id, json!({"branch": CARD, "head": sha("h2"), "clean": true, "dirty": [], "bundle": false}));
    let after = s.engine_to(CARD, "builder");
    assert_eq!(after.len(), before, "stale Join the base must be suppressed");
    assert!(s.card(CARD).join.is_none());
}

#[test]
fn branch_review_paths_include_files_reverted_to_base_in_round_two() {
    let mut s = Sim::new();
    s.through_brief(CARD, "web");
    s.turn("web-1/builder", common::reply("built", "Done"));
    s.take(CARD, "h1", "base1", &["src/a.rs", "src/reverted.rs"]);
    s.checks(CARD, 0, &[]);
    s.candidate(CARD);
    s.round_asked(CARD);
    let finding = json!({"file": "src/reverted.rs", "line": 1, "summary": "revert", "proof": "proof"});
    s.round_ends(CARD, &[], &[finding]);
    s.proofs_copied();
    s.suite(CARD, 0);
    s.operator(json!({"triage": {"card": CARD, "fix": ["1"]}})).unwrap();
    s.settle_actions();
    s.imported(CARD);

    // Builder reverts src/reverted.rs to base so round 2's card.contents only lists src/a.rs.
    s.turn("web-1/builder", common::reply("built", "Reverted"));
    s.take(CARD, "h2", "base1", &["src/a.rs"]);
    let paths = mork_core::reviews::gate::paths(&s.state, &s.card(CARD));
    assert!(paths.contains("src/a.rs"), "{paths:?}");
    assert!(paths.contains("src/reverted.rs"), "reverted round-1 file must stay in round-2 paths: {paths:?}");
}

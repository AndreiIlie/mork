use super::*;
use mork_types::protocol::ErrorCode;
use mork_types::work::{ActionFailure, PrSeen, PrState};

fn open(head: &str, approved: bool) -> PrSeen {
    PrSeen {
        pr: 7,
        head: head.into(),
        approved,
        dest: Some("main".into()),
        state: PrState::Open,
        merge_commit: None,
        merge_parents: vec![],
    }
}

impl Engine {
    fn publish(&mut self, head: &str) {
        let push = self.start_action(|w| matches!(w, ActionWhat::Push {commit, ..} if commit == head));
        self.done(push, json!({}));
        let pr = self.start_action(|w| matches!(w, ActionWhat::OpenPr { .. }));
        self.done(pr, json!({"pr":7}));
        assert!(self.state.asks.values().any(|a| a.open && a.place == CARD && a.kind == AskKind::ApprovePr));
        assert!(self.landings().is_empty());
    }

    fn read(&mut self, card: &str, seen: PrSeen) {
        self.send(Event::PrRead { card: card.into(), seen, before_merge: false });
    }

    fn expect_merge(&self, head: &str, base: &str) {
        assert!(matches!(self.landings().as_slice(),
            [ActionWhat::Merge {pr:7, head:h, base:b, dest:Some(dest), ..}]
            if h == head && b == base && dest == "main"));
    }

    fn merge_refused(&mut self, failure: ActionFailure) {
        self.read(CARD, open(HEAD, true));
        self.expect_merge(HEAD, BASE);
        let id = self.start_action(|w| matches!(w, ActionWhat::Merge { .. }));
        self.send(Event::ActionReturned { id, result: Err(failure) });
        assert!(self.landings().is_empty());
    }
}

fn published(mode: MergeMode) -> Engine {
    let mut e = Engine::hosted(mode);
    e.verify(CARD, HEAD, BASE);
    e.review(CARD, HEAD, None);
    e.publish(HEAD);
    e
}

#[test]
fn seats_and_orchestrators_cannot_merge_and_only_approval_of_the_verified_head_triggers_merge() {
    let mut e = published(MergeMode::Approval);
    for from in [Sender::Agent("app-1/builder".into()), Sender::Orchestrator("app".into())] {
        let merge = Command::Merge { card: CARD.into() };
        let review = Command::ReviewMerge { project: "app".into(), pr: 7, difficulty: "2.0".into() };
        for cmd in [merge, review] {
            let d = e.send(Event::Command { from: from.clone(), cmd });
            assert_eq!(d.answer.unwrap().unwrap_err().code, ErrorCode::Buzz);
        }
    }
    e.read(CARD, open(HEAD, false));
    assert!(e.landings().is_empty());
    e.read(CARD, open(HEAD, true));
    e.expect_merge(HEAD, BASE);

    // The verified head must match even when the approved outside push is already known.
    for pushed in [HEAD, "outside"] {
        let mut other = published(MergeMode::Approval);
        other.state.cards.get_mut(CARD).unwrap().pushed = Some(pushed.into());
        other.read(CARD, open("outside", true));
        assert!(other.landings().is_empty());
    }
}

#[test]
fn an_approved_pr_needs_fresh_approval_after_a_new_head_is_published() {
    let mut e = published(MergeMode::Approval);
    e.merge_refused(ActionFailure::Conflict {
        words: "conflict".into(),
        tip: Some("new-base".into()),
        files: vec!["lib.rs".into()],
    });
    e.import("new-base");
    e.verify(CARD, "joined", "new-base");
    e.review(CARD, "joined", None);
    e.publish("joined");
    e.read(CARD, open(HEAD, true));
    e.read(CARD, open("joined", false));
    assert!(e.landings().is_empty());
    e.read(CARD, open("joined", true));
    e.expect_merge("joined", "new-base");
}

#[test]
fn a_moved_base_reverifies_the_approved_head_and_merges_only_while_approval_stands() {
    for approved in [true, false] {
        let mut e = Engine::hosted(MergeMode::Approval).with_suite();
        e.verify(CARD, HEAD, BASE);
        e.review(CARD, HEAD, None);
        e.suite(CARD, HEAD, HEAD, IMAGE, 0);
        e.publish(HEAD);
        e.merge_refused(ActionFailure::Moved { words: "advanced".into(), tip: "next".into() });
        assert!(matches!(e.work(CARD), Purpose::Candidate {head, on, ..} if head == HEAD && on == "next"));
        e.answer(
            CARD,
            json!({"commit":"combined", "tree":"new-tree", "conflicts":[],
                              "contents":{"lib.rs":HEAD}, "image":IMAGE}),
        );
        e.candidate_checks(CARD, "combined", "new-tree", IMAGE, 0);
        e.read(CARD, open(HEAD, true));
        assert!(e.landings().is_empty());
        e.suite(CARD, "combined", "new-tree", IMAGE, 0);
        assert!(e.landings().is_empty());
        e.read(CARD, open(HEAD, approved));
        if approved {
            e.expect_merge(HEAD, "next");
        } else {
            assert!(e.landings().is_empty());
        }
    }
}

#[test]
fn manual_merge_waits_for_the_forge_even_when_the_operator_has_approved() {
    let mut e = published(MergeMode::Manual);
    e.read(CARD, open(HEAD, true));
    assert!(e.landings().is_empty());
    assert!(e.records("card.landed").next().is_none());
    e.read(
        CARD,
        PrSeen {
            state: PrState::Merged,
            merge_commit: Some("merged".into()),
            merge_parents: vec![BASE.into(), HEAD.into()],
            ..open(HEAD, true)
        },
    );
    assert_eq!(only(e.records("card.landed"))["after"], "merged");
    assert!(e.landings().is_empty());
}

#[test]
fn a_new_pr_destination_with_the_same_head_starts_exactly_one_fresh_verification() {
    let mut e = Engine::hosted(MergeMode::Approval);
    if let ForgeConfig::Bitbucket { review_tag, .. } = &mut e.config.projects.get_mut("app").unwrap().forge {
        *review_tag = Some("Review".into());
    }
    e.read_open_pr("release");
    e.fetch_tips(json!({"base_tip":BASE, "tips":{"release":"old-base"}}));
    e.candidate(PR, HEAD, "old-base", HEAD, HEAD);
    e.candidate_checks(PR, HEAD, HEAD, IMAGE, 0);
    e.review(PR, HEAD, None);
    assert_eq!(only(e.records("entry.finished"))["on"], "old-base");

    e.read_open_pr("main");
    e.read(PR, open(HEAD, true));
    assert!(e.landings().is_empty());
    e.fetch(BASE);
    let again = e.read_open_pr("main");
    assert!(again.intents.is_empty());
    assert_eq!(e.records("merge.slot").filter(|r| r["on"] == BASE).count(), 1);
    e.candidate(PR, HEAD, BASE, "combined", HEAD);
    e.candidate_checks(PR, "combined", HEAD, IMAGE, 0);
    e.read(PR, open(HEAD, true));
    e.expect_merge(HEAD, BASE);
}

#[test]
fn a_suite_retried_in_a_different_image_needs_fresh_checks() {
    for image in [IMAGE, "image-b"] {
        let mut e = Engine::pr_candidate();
        e.candidate_checks(PR, HEAD, HEAD, IMAGE, 0);
        e.review(PR, HEAD, None);
        e.cut(PR);
        e.resume(PR);
        e.suite(PR, HEAD, HEAD, image, 0);
        if image != IMAGE {
            assert!(e.records("entry.finished").next().is_none());
            e.read(PR, open(HEAD, true));
            assert!(e.landings().is_empty());
            e.candidate_checks(PR, HEAD, HEAD, image, 0);
        }
        assert_eq!(only(e.records("entry.finished"))["failed"], false);
        e.read(PR, open(HEAD, true));
        e.expect_merge(HEAD, BASE);
    }
}

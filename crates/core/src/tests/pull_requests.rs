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

fn finished_colleague(merge_asked: bool) -> Engine {
    let mut e = Engine::pr_candidate();
    e.candidate_checks(PR, HEAD, HEAD, IMAGE, 0);
    e.review(PR, HEAD, None);
    e.suite(PR, HEAD, HEAD, IMAGE, 0);
    assert_eq!(only(e.records("entry.finished"))["failed"], false);
    if merge_asked {
        let mut c = e.state.cards[PR].clone();
        c.review.as_deref_mut().unwrap().merge = true;
        e.state.commit(&[Change::PutCard(Box::new(c))]);
    }
    e
}

fn call_colleague(e: &mut Engine, seen: PrSeen) {
    let card = e.state.cards[PR].clone();
    let d = e.with_ctx(|ctx| {
        let mut p = crate::post::Poster::for_ctx(&e.state, ctx);
        crate::queue::approval::colleague(&mut p, &card, &seen, ctx);
        let mut d = Decision::default();
        p.finish(&mut d);
        d
    });
    e.state.commit(&d.changes);
    e.journal.extend(d.journal);
}

fn operator_notes(e: &Engine, needle: &str) -> usize {
    e.state.messages_in(PR).filter(|m| m.to.as_deref() == Some("operator") && m.text.contains(needle)).count()
}

#[test]
fn a_colleagues_pr_merges_only_when_every_approval_and_run_condition_holds() {
    let mut base_ok = finished_colleague(false);
    base_ok.read(PR, open(HEAD, true));
    base_ok.expect_merge(HEAD, BASE);
    base_ok.read(PR, open(HEAD, true));
    base_ok.expect_merge(HEAD, BASE);

    let mut asked_ok = finished_colleague(true);
    let release = PrSeen { dest: Some("release".into()), ..open(HEAD, true) };
    asked_ok.read(PR, release);
    assert!(matches!(asked_ok.landings().as_slice(),
        [ActionWhat::Merge {pr:7, head:h, base:b, dest:Some(d), ..}]
        if h == HEAD && b == BASE && d == "release"));

    let mut e = finished_colleague(false);
    let mut unapproved = clone_engine(&e);
    unapproved.read(PR, open(HEAD, false));
    assert!(unapproved.landings().is_empty());

    let mut unwatched = clone_engine(&e);
    unwatched.read(PR, PrSeen { dest: Some("release".into()), ..open(HEAD, true) });
    assert!(unwatched.landings().is_empty());

    let mut no_dest = finished_colleague(true);
    no_dest.read(PR, PrSeen { dest: None, ..open(HEAD, true) });
    assert!(no_dest.landings().is_empty());

    let mut manual = clone_engine(&e);
    if let ForgeConfig::Bitbucket { merge, .. } = &mut manual.config.projects.get_mut("app").unwrap().forge {
        *merge = MergeMode::Manual;
    }
    manual.read(PR, open(HEAD, true));
    assert!(manual.landings().is_empty());

    let mut paused = clone_engine(&e);
    paused.state.cards.get_mut(PR).unwrap().paused = true;
    paused.read(PR, open(HEAD, true));
    assert!(paused.landings().is_empty());

    let mut wrong_pr = clone_engine(&e);
    wrong_pr.state.cards.get_mut(PR).unwrap().pr = Some(8);
    wrong_pr.read(PR, open(HEAD, true));
    assert!(wrong_pr.landings().is_empty());

    // Call colleague directly so queue::pr::pr_read does not shadow its own state guard.
    let mut closed = clone_engine(&e);
    call_colleague(&mut closed, PrSeen { state: PrState::Declined, ..open(HEAD, true) });
    assert!(closed.landings().is_empty());

    let mut owned = clone_engine(&e);
    let mut ours = put_card(&mut owned, CARD, "app", Mode::Full, Stage::Merging);
    ours.pr = Some(7);
    owned.state.commit(&[Change::PutCard(Box::new(ours))]);
    owned.read(PR, open(HEAD, true));
    assert!(owned.landings().is_empty());

    let mut unfinished = clone_engine(&e);
    unfinished.state.cards.get_mut(PR).unwrap().review.as_deref_mut().unwrap().finished = None;
    unfinished.read(PR, open(HEAD, true));
    assert!(unfinished.landings().is_empty());

    let mut wrong_head = clone_engine(&e);
    wrong_head.read(PR, open("other", true));
    assert!(wrong_head.landings().is_empty());

    let mut failed = clone_engine(&e);
    failed.state.cards.get_mut(PR).unwrap().review.as_deref_mut().unwrap().finished.as_mut().unwrap().failed = true;
    failed.read(PR, open(HEAD, true));
    failed.read(PR, open(HEAD, true));
    assert!(failed.landings().is_empty());
    assert_eq!(operator_notes(&failed, "conflicted or failed"), 1);

    let mut not_entry = clone_engine(&e);
    not_entry.state.cards.get_mut(PR).unwrap().review.as_deref_mut().unwrap().of = Some(CARD.into());
    not_entry.read(PR, open(HEAD, true));
    assert!(not_entry.landings().is_empty());

    e.state.cards.get_mut(PR).unwrap().landing = Some(mork_types::card::Landing::Approval {
        tree: Some(HEAD.into()),
        base: BASE.into(),
        commit: Some(HEAD.into()),
        verified: true,
    });
    e.read(PR, open(HEAD, true));
    assert!(e.landings().is_empty());
}

#[test]
fn a_reopened_review_card_keeps_its_foreman_and_session() {
    let foreman = format!("{PR}/foreman");
    for closed in [false, true] {
        let mut e = if closed { Engine::pr_candidate() } else { finished_colleague(false) }.with_scores();
        let mut a = e.state.agents[foreman.as_str()].clone();
        a.session = Some("review-session".into());
        // Enough turns to be owed a closing turn: without one, a closed card's seat is removed at once.
        a.session_started = true;
        a.ran.turns = 3;
        a.ran.tools = true;
        a.last_turn_ms = Some(e.now);
        e.state.commit(&[Change::PutAgent(a)]);
        e.set_pair(&foreman, Cli::Codex, None, 0);
        if closed {
            e.operator(Command::Close { card: PR.into(), why: "later".into(), fault: Default::default() });
            assert!(e.state.agents[foreman.as_str()].retiring.as_ref().is_some_and(|r| r.remove));
        } else {
            let posted = e.start_action(
                |w| matches!(w, ActionWhat::Comment { body, .. } if body == crate::reviews::results::NO_FINDINGS),
            );
            e.done(posted, json!({"id":1}));
        }
        assert!(!e.state.cards[PR].stage.is_live());

        e.operator(Command::Review { project: "app".into(), pr: 7, difficulty: "2.0".into() });
        assert!(e.state.cards[PR].run == 2 && e.state.cards[PR].stage.is_live());
        let seat = only(e.state.agents.values().filter(|a| a.place == PR));
        assert_eq!((seat.key.as_str(), seat.session.as_deref()), (foreman.as_str(), Some("review-session")));
        assert!(seat.retiring.as_ref().is_none_or(|r| !r.remove), "the closing turn would remove the reopened foreman");
    }
}

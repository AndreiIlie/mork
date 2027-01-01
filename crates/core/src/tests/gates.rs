use super::*;

#[test]
fn only_passing_checks_on_the_submitted_commit_allow_landing_or_publication() {
    for mut e in [Engine::local(), Engine::hosted(MergeMode::Approval)] {
        e.submit(CARD, HEAD, BASE);
        assert!(e.records("merge.queued").next().is_none());
        assert!(e.landings().is_empty());
        e.check(CARD, HEAD, 1);
        assert!(!e.pending().any(|a| matches!(a.what, ActionWhat::Fetch { .. })));
        assert!(e.landings().is_empty());
        e.verify(CARD, "fixed", BASE);
        assert!(e.landings().is_empty());
        e.review(CARD, "fixed", None);
        if e.config.projects["app"].forge.hosted() {
            assert!(matches!(e.landings().as_slice(), [ActionWhat::Push {commit, ..}] if commit == "fixed"));
        } else {
            e.expect_move(CARD, BASE, "fixed");
        }
    }
}

fn settle_finding(e: &mut Engine, declined: bool) {
    let card = crate::reviews::gate::id_of(&e.state.cards[CARD]);
    e.operator(Command::Resolve { card, n: 1, declined: Some(declined), dropped: None });
}

#[test]
fn a_new_commit_reuses_review_only_for_approved_contents_with_no_open_finding() {
    for (file, needs_review, open_finding) in [(HEAD, false, false), ("changed", true, false), (HEAD, true, true)] {
        let mut e = Engine::local().with_suite();
        e.verify(CARD, HEAD, BASE);
        e.review(CARD, HEAD, None);
        e.suite(CARD, HEAD, HEAD, IMAGE, 1);
        e.import(BASE);
        if open_finding {
            e.verify(CARD, "other", BASE);
            e.review(CARD, "other", Some(ISSUE));
            e.suite(CARD, "other", "other", IMAGE, 0);
            e.import(BASE);
        }
        e.verify_file(CARD, "amended", BASE, file);
        e.suite(CARD, "amended", file, IMAGE, 0);
        if needs_review {
            assert!(e.landings().is_empty());
            if open_finding {
                settle_finding(&mut e, false);
            }
            e.review(CARD, "amended", None);
        }
        e.expect_move(CARD, BASE, "amended");
    }
}

#[test]
fn declining_every_finding_covers_only_the_reviewed_head_base_and_contents() {
    for (head, base, file) in [(HEAD, BASE, HEAD), ("amend", BASE, HEAD), (HEAD, "other", HEAD), (HEAD, BASE, "edit")] {
        let mut e = Engine::hosted(MergeMode::Approval);
        e.verify(CARD, HEAD, BASE);
        e.review(CARD, HEAD, Some(ISSUE));
        e.import(BASE);
        settle_finding(&mut e, true);
        // A merge onto an outside push can change the candidate's files with the submitted head and base unchanged.
        e.state.cards.get_mut(CARD).unwrap().pushed = Some("outside".into());
        e.submit_file(CARD, head, base, HEAD);
        e.check(CARD, head, 0);
        e.fetch(base);
        assert!(matches!(e.work(CARD), Purpose::Candidate { pushed:Some(p), .. } if p == "outside"));
        e.answer(
            CARD,
            json!({"commit":"combined", "tree":file, "contents":{"lib.rs":file},
                              "conflicts":[], "onto_pushed":true, "image":IMAGE}),
        );
        e.candidate_checks(CARD, "combined", file, IMAGE, 0);
        if (head, base, file) != (HEAD, BASE, HEAD) {
            assert!(e.landings().is_empty());
            e.review(CARD, "combined", None);
        }
        assert!(matches!(e.landings().as_slice(), [ActionWhat::Push {commit, ..}] if commit == "combined"));
    }
}

fn remembered(project: &str, tree: &str, command: &str, image: &str) -> Engine {
    let mut e = Engine::local().with_suite();
    e.state.commit(&[Change::AddPass(mork_types::lease::Pass {
        project: project.into(),
        tree: tree.into(),
        command: vec![command.into()],
        image: Some(image.into()),
    })]);
    e
}

#[test]
fn a_configured_suite_must_pass_or_match_a_prior_pass_and_an_absent_suite_is_reported() {
    for (project, tree, command, image) in [
        ("app", HEAD, "suite", IMAGE),
        ("other", HEAD, "suite", IMAGE),
        ("app", "old", "suite", IMAGE),
        ("app", HEAD, "old", IMAGE),
        ("app", HEAD, "suite", "old"),
    ] {
        let mut e = remembered(project, tree, command, image);
        e.verify(CARD, HEAD, BASE);
        e.review(CARD, HEAD, None);
        if (project, tree, command, image) != ("app", HEAD, "suite", IMAGE) {
            assert!(e.landings().is_empty());
            e.suite(CARD, HEAD, HEAD, IMAGE, 0);
        }
        e.expect_move(CARD, BASE, HEAD);
    }

    let mut e = Engine::local();
    e.verify(CARD, HEAD, BASE);
    let rows = e.room().overview.unwrap().live;
    assert_eq!(only(rows.iter().filter(|r| r.name == "Suite")).words, crate::queue::runs::NO_SUITE);
    e.review(CARD, HEAD, None);
    e.expect_move(CARD, BASE, HEAD);
}

#[test]
fn a_failed_review_returns_findings_and_the_fix_needs_checks_and_review() {
    let mut e = Engine::local();
    e.verify(CARD, HEAD, BASE);
    e.review(CARD, HEAD, Some(ISSUE));
    assert!(e.landings().is_empty());
    e.import(BASE);
    assert!(only(e.requests()).contains(ISSUE));
    e.verify(CARD, "fix", BASE);
    settle_finding(&mut e, false);
    assert!(e.landings().is_empty());
    e.review(CARD, "fix", None);
    e.expect_move(CARD, BASE, "fix");
}

#[test]
fn a_suite_failure_returns_once_with_any_findings_after_both_finish() {
    for (finding, suite_first) in [(Some(ISSUE), false), (Some(ISSUE), true), (None, true)] {
        let mut e = Engine::local().with_suite();
        e.verify(CARD, HEAD, BASE);
        if suite_first {
            e.suite(CARD, HEAD, HEAD, IMAGE, 1);
        } else {
            e.review(CARD, HEAD, finding);
        }
        assert!(e.requests().next().is_none() && e.landings().is_empty());
        assert!(!e.state.owed_work.values().any(crate::queue::joins::is_import));
        if suite_first {
            e.review(CARD, HEAD, finding);
        } else {
            e.suite(CARD, HEAD, HEAD, IMAGE, 1);
        }
        e.import(BASE);
        let request = only(e.requests());
        assert!(request.contains(FAILURE));
        assert_eq!(request.contains(ISSUE), finding.is_some());
        assert!(e.landings().is_empty());
    }
}

#[test]
fn a_late_check_on_an_older_commit_neither_passes_nor_fails_the_new_submission() {
    for exit in [0, 1] {
        let mut e = Engine::local();
        e.submit(CARD, "new", BASE);
        let old = e.record(Purpose::Check { card: CARD.into(), head: HEAD.into(), fork: BASE.into() });
        e.finish(old, checks(HEAD, IMAGE, exit), vec![]);
        assert!(e.records("checks.result").next().is_none());
        assert!(e.records("merge.queued").next().is_none());
        assert!(e.requests().next().is_none());
        e.check(CARD, "new", 0);
        e.fetch(BASE);
        assert!(matches!(e.work(CARD), Purpose::Candidate {head, ..} if head == "new"));
    }
}

fn interrupt(e: &mut Engine, card: &str, cut: bool) {
    if cut {
        e.cut(card);
    } else if card == CARD {
        e.check(card, HEAD, 127);
    } else if matches!(e.work(card), Purpose::TrainRun { checks: true, .. }) {
        e.candidate_checks(card, HEAD, HEAD, IMAGE, 127);
    } else {
        e.suite(card, HEAD, HEAD, IMAGE, 127);
    }
}

#[test]
fn interrupted_and_untrusted_runs_need_a_fresh_pass_and_hold_candidates_for_resume() {
    for cut in [true, false] {
        let mut e = Engine::local();
        e.submit(CARD, HEAD, BASE);
        interrupt(&mut e, CARD, cut);
        if !cut {
            e.held(CARD, AskKind::Checks);
        }
        assert!(e.records("merge.queued").next().is_none());
        e.resume(CARD);
        assert!(e.records("merge.queued").next().is_none());
        e.check(CARD, HEAD, 0);
        e.fetch(BASE);
        assert!(matches!(e.work(CARD), Purpose::Candidate {head, ..} if head == HEAD));

        let mut e = Engine::pr_candidate();
        interrupt(&mut e, PR, cut);
        e.held(PR, if cut { AskKind::Cut } else { AskKind::Checks });
        e.resume(PR);
        e.candidate_checks(PR, HEAD, HEAD, IMAGE, 0);
        e.review(PR, HEAD, None);
        interrupt(&mut e, PR, cut);
        e.held(PR, if cut { AskKind::Cut } else { AskKind::Error });
        assert!(e.records("entry.finished").next().is_none());
    }
}

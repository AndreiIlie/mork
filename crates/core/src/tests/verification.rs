use super::*;
use crate::container::clones::{Work, work};
use crate::container::runs::PLACE;

const LOG: &str = "/home/work/app-1/suite-logs/job.out";

fn place(e: &Engine, w: &Purpose) -> Work {
    work(&e.state, &e.config, w)
}

fn stand(e: &mut Engine, card: &str, clone: i64, at: Option<&str>) {
    e.container(card, "verify", at);
    let mut c = e.state.containers[format!("{card}/verify").as_str()].clone();
    c.candidate = Some(clone);
    e.state.commit(&[Change::PutContainer(Box::new(c))]);
}

fn submitted(e: &mut Engine) {
    e.submit(CARD, HEAD, BASE);
    e.fetch(BASE);
    e.candidate(CARD, HEAD, BASE, HEAD, HEAD);
}

fn logged(mut run: Value) -> Value {
    run["logs"] = json!({CARD: LOG});
    run
}

// The run left its clone with these tracked files changed, or at another commit.
fn changed(mut run: Value, paths: &[&str], head: &str) -> Value {
    run["after"]["head"] = json!(head);
    run["after"]["tracked_clean"] = json!(paths.is_empty());
    run["after"]["changed"] = json!(paths);
    run
}

#[test]
fn every_run_of_a_candidate_waits_for_a_container_of_its_own_and_never_for_the_builders_turn() {
    let mut e = Engine::local().with_suite();
    submitted(&mut e);
    e.config.pools.insert("codex".into(), PoolConfig { monthly: Some(1), ..Default::default() });
    e.set_pair(BUILDER, Cli::Codex, None, 0);
    for suite in [false, true] {
        let run = e.work(CARD).clone();
        let Purpose::TrainRun { clone, .. } = run else { panic!("no run is owed") };
        if !suite {
            assert!(matches!(place(&e, &run), Work::Waits));
            stand(&mut e, CARD, clone, None);
            assert!(matches!(place(&e, &run), Work::Waits));
            stand(&mut e, CARD, clone, Some(HEAD));
            e.say("builder", "GO-ON");
            e.start_turn(BUILDER);
        }
        assert!(matches!(place(&e, &run), Work::In(name) if name == "app-1/verify"));
        if !suite {
            e.candidate_checks(CARD, HEAD, HEAD, IMAGE, 0);
        }
    }
    e.suite(CARD, HEAD, HEAD, IMAGE, 0);
    assert!(e.state.jobs.values().any(|j| j.owner.as_str() == BUILDER && j.settled.is_none()));
    e.review(CARD, HEAD, None);
    e.expect_move(CARD, BASE, HEAD);
}

#[test]
fn a_builders_turn_starts_while_a_run_is_under_way() {
    let mut e = Engine::local();
    submitted(&mut e);
    let Purpose::TrainRun { clone, .. } = e.work(CARD) else { panic!("no run is owed") };
    let clone = *clone;
    stand(&mut e, CARD, clone, Some(HEAD));
    let run = e.start_job(CARD);
    e.config.pools.insert("codex".into(), PoolConfig { monthly: Some(1), ..Default::default() });
    e.set_pair(BUILDER, Cli::Codex, None, 0);
    e.say("builder", "GO-ON");
    assert!(e.state.jobs[&run].settled.is_none());
    assert_eq!(e.due(), vec![BUILDER]);
}

#[test]
fn a_colleagues_pr_runs_in_a_container_of_its_own_and_a_report_in_none() {
    let mut e = Engine::pr_candidate();
    let run = e.work(PR).clone();
    let Purpose::TrainRun { clone, .. } = run else { panic!("no run is owed") };
    stand(&mut e, PR, clone, Some(HEAD));
    assert!(matches!(place(&e, &run), Work::In(name) if name == format!("{PR}/verify")));

    for (mode, serves) in [(Mode::Full, true), (Mode::Review, true), (Mode::Report, false)] {
        let card = Card::new("app-9".into(), "app", "Title", mode, 1, 1);
        assert_eq!(crate::container::verify::serves(&card), serves);
    }
}

#[test]
fn a_project_with_no_checks_and_no_suite_runs_nothing() {
    let mut e = Engine::local();
    e.config.projects.get_mut("app").unwrap().checks = None;
    submitted(&mut e);
    assert!(!e.state.owed_work.values().any(|w| matches!(w, Purpose::TrainRun { .. })));
    e.review(CARD, HEAD, None);
    e.expect_move(CARD, BASE, HEAD);
}

#[test]
fn a_failed_run_names_where_the_builder_reads_its_whole_log() {
    let seen = "/run/mork/inputs/suite-logs/job.out";
    for suite in [false, true] {
        let mut e = Engine::local().with_suite();
        submitted(&mut e);
        if suite {
            e.candidate_checks(CARD, HEAD, HEAD, IMAGE, 0);
            e.review(CARD, HEAD, None);
        }
        let mut failed = logged(run(HEAD, HEAD, IMAGE, 1, !suite));
        if suite {
            failed["output"] = json!(format!("{FAILURE}\nThe full log: /home/jobs/job/io/suite.out"));
        }
        e.answer(CARD, failed);
        e.import(BASE);
        let request = only(e.requests());
        assert!(request.contains(&format!("The full log: {seen}")) && request.contains(PLACE), "{request}");
        assert_eq!(request.matches("The full log:").count(), 1);
    }

    let mut e = Engine::local();
    submitted(&mut e);
    let mut failed = logged(run(HEAD, HEAD, IMAGE, 1, false));
    (failed["ran"], failed["exit"]) = (json!(false), json!(null));
    failed["install"] = json!({"exit":1, "output":format!("no package\nThe full log: {LOG}"), "command":"install"});
    e.answer(CARD, failed);
    e.import(BASE);
    let request = only(e.requests());
    assert!(request.contains("The install failed (exit 1)") && request.contains(seen), "{request}");
}

#[test]
fn a_run_that_changes_its_clone_goes_back_to_the_builder_and_counts_for_nothing() {
    for (paths, head, named) in [(&["src/a.rs", "b.lock"][..], HEAD, "src/a.rs, b.lock"), (&[], "moved", "moved")] {
        for exit in [0, 1, 127] {
            let mut e = Engine::local().with_suite();
            submitted(&mut e);
            e.answer(CARD, changed(run(HEAD, HEAD, IMAGE, exit, true), paths, head));
            assert_eq!(only(e.records("checks.result"))["result"], "void");
            assert!(e.state.cards[CARD].gates.pass.is_none());
            e.import(BASE);
            assert!(only(e.requests()).contains(named));

            let mut e = Engine::local().with_suite();
            submitted(&mut e);
            e.candidate_checks(CARD, HEAD, HEAD, IMAGE, 0);
            e.answer(CARD, changed(run(HEAD, HEAD, IMAGE, exit, false), paths, head));
            assert!(e.state.passes.is_empty() && e.requests().next().is_none());
            e.review(CARD, HEAD, Some(ISSUE));
            e.import(BASE);
            let request = only(e.requests());
            assert!(request.contains(named) && request.contains(ISSUE), "{request}");
            assert!(!e.state.asks.values().any(|a| a.open && a.color == Color::Red));
            assert_eq!(e.records("suite.uncounted").count(), usize::from(exit != 1));
        }
    }

    let mut e = Engine::pr_candidate();
    e.answer(PR, changed(run(HEAD, HEAD, IMAGE, 0, true), &["src/a.rs"], HEAD));
    e.held(PR, AskKind::Error);
}

#[test]
fn a_clone_that_isnt_the_commit_as_its_run_starts_holds_the_card() {
    for (key, value) in [("head", json!("other")), ("clean", json!(false))] {
        let mut e = Engine::local();
        submitted(&mut e);
        let mut wrong = run(HEAD, HEAD, IMAGE, 0, true);
        wrong["before"][key] = value;
        e.answer(CARD, wrong);
        e.held(CARD, AskKind::Error);
        assert!(e.requests().next().is_none() && e.state.cards[CARD].gates.pass.is_none());
    }
}

#[test]
fn a_lost_container_holds_the_card_and_resume_runs_the_same_commit_in_a_new_one() {
    let mut e = Engine::local().with_suite();
    submitted(&mut e);
    for suite in [false, true] {
        let Purpose::TrainRun { clone: old, .. } = e.work(CARD).clone() else { panic!("no run is owed") };
        let id = e.start_job(CARD);
        e.send(Event::JobEnded { id, end: JobEnd::Failed { words: "its container is gone".into() } });
        e.held(CARD, if suite { AskKind::Error } else { AskKind::Checks });
        e.resume(CARD);
        assert!(matches!(e.work(CARD), Purpose::TrainRun { commit, clone, .. } if commit == HEAD && *clone != old));
        if suite {
            e.suite(CARD, HEAD, HEAD, IMAGE, 0);
        } else {
            e.candidate_checks(CARD, HEAD, HEAD, IMAGE, 0);
            e.review(CARD, HEAD, None);
        }
    }
    e.expect_move(CARD, BASE, HEAD);
}

#[test]
fn a_submitted_card_waits_for_its_old_run_to_end_and_then_starts() {
    let mut e = Engine::local();
    e.submit(CARD, HEAD, BASE);
    let mut c = e.state.cards[CARD].clone();
    c.landing = Some(mork_types::card::Landing::Queued { at: 1 });
    e.state.commit(&[Change::PutCard(Box::new(c))]);
    let (card, commit, on) = (CARD.into(), HEAD.into(), BASE.into());
    let id = e.record(Purpose::TrainRun { card, commit, on, clone: 0, checks: true, test: None });
    let mut old = e.state.jobs[&id].clone();
    old.stop_requested = true;
    e.state.commit(&[Change::PutJob(Box::new(old))]);
    e.send(Event::Tick);
    assert!(matches!(e.state.cards[CARD].landing, Some(mork_types::card::Landing::Queued { .. })));
    e.finish(id, run(HEAD, HEAD, IMAGE, 1, true), vec![]);
    assert!(e.requests().next().is_none());
    assert!(matches!(e.state.cards[CARD].landing, Some(mork_types::card::Landing::Fetch { .. })));
    e.checked(CARD, (HEAD, HEAD), BASE, 0);
}

#[test]
fn a_fix_and_a_join_each_get_a_container_for_their_own_commit() {
    let mut e = Engine::local();
    submitted(&mut e);
    let Purpose::TrainRun { clone: first, .. } = e.work(CARD).clone() else { panic!("no run is owed") };
    e.candidate_checks(CARD, HEAD, HEAD, IMAGE, 1);
    e.import(BASE);
    e.submit(CARD, "fix", BASE);
    // The base moved since the fix was taken: its builder merges the new tip, though Git merges it cleanly.
    e.fetch("new-base");
    e.candidate(CARD, "fix", "new-base", "combined", "combined");
    assert!(!e.state.owed_work.values().any(|w| matches!(w, Purpose::TrainRun { .. })));
    e.import("new-base");
    e.submit(CARD, "joined", "new-base");
    e.fetch("new-base");
    e.candidate(CARD, "joined", "new-base", "joined", "joined");
    assert!(matches!(e.work(CARD), Purpose::TrainRun { commit, clone, .. } if commit == "joined" && *clone != first));
    e.candidate_checks(CARD, "joined", "joined", IMAGE, 0);
    e.review(CARD, "joined", None);
    e.expect_move(CARD, "new-base", "joined");
}

#[test]
fn a_landing_stands_on_the_image_its_runs_used_whatever_the_builders_is() {
    let mut e = Engine::local();
    e.verify(CARD, HEAD, BASE);
    let mut builder = e.state.containers[BUILDER].clone();
    builder.image_id = Some("image-b".into());
    e.state.commit(&[Change::PutContainer(Box::new(builder))]);
    e.review(CARD, HEAD, None);
    e.expect_move(CARD, BASE, HEAD);
    let id = e.start_action(|w| matches!(w, ActionWhat::MoveBase { .. }));
    e.done(id, json!({}));
    assert_eq!(only(e.records("card.landed"))["head"], HEAD);
}

#[test]
fn a_standalone_review_reports_review_and_suite_together() {
    let status = |e: &Engine| only(crate::views::status::status_lines(&e.state).into_iter());
    let mut e = Engine::pr_candidate();
    assert!(status(&e).contains("  merging (checks)  "), "{}", status(&e));
    e.candidate_checks(PR, HEAD, HEAD, IMAGE, 0);
    assert!(status(&e).contains("  merging (review and suite)  "), "{}", status(&e));
    e.review(PR, HEAD, None);
    assert!(status(&e).contains("  merging (suite)  "), "{}", status(&e));

    let mut e = Engine::pr_candidate();
    e.candidate_checks(PR, HEAD, HEAD, IMAGE, 0);
    e.suite(PR, HEAD, HEAD, IMAGE, 0);
    assert!(status(&e).contains("  merging (review)  "), "{}", status(&e));
}

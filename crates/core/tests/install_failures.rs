// fac-998: candidate install failures stop verification before checks on review entries and report accurately.

// why: test code: a failed unwrap is the test failing.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::{Sim, contents, reply, sha};
use mork_core::decide::Event;
use mork_core::reviews::results::NO_FINDINGS;
use mork_core::views::{outside::Outside, place::place};
use mork_types::action::ActionWhat;
use mork_types::ask::AskKind;
use mork_types::card::{Candidate, Landing};
use mork_types::config::{ForgeConfig, MergeMode};
use mork_types::lease::Pass;
use mork_types::review::{Contents, DiffSize, Thread};
use mork_types::work::{CheckRun, Checkout, FinalRun, Made, OpenPr, Purpose};
use mork_types::{CardId, Sha};
use serde_json::{Value, json};

const PR: &str = "pr-ex-5603";
const FINDING: &str = "bug in a";

fn open_pr(pr: u64, head: &Sha) -> OpenPr {
    OpenPr {
        review_requested: false,
        pr,
        author: "colleague".into(),
        title: format!("PR {pr}"),
        branch: format!("feat-{pr}"),
        head: head.clone(),
        fork: false,
        ours: false,
        dest: "master".into(),
        updated: String::new(),
        link: String::new(),
        description: String::new(),
        tickets: Vec::new(),
    }
}

fn manual_forge(s: &mut Sim) {
    s.config.projects.get_mut("ex").unwrap().forge = ForgeConfig::Bitbucket {
        workspace: "ws".into(),
        slug: "ex".into(),
        review_tag: None,
        merge: MergeMode::Manual,
    };
}

fn settle_fetch(s: &mut Sim, project: &str, branch: &str, head: &Sha) {
    let of = |w: &ActionWhat| matches!(w, ActionWhat::Fetch { project: p, .. } if p == project);
    for a in s.pending().into_iter().filter(|a| of(&a.what)) {
        let base = sha("base1");
        s.returned(&a.id, Ok(json!({"base_tip": base, "tips": {"master": base, "release": base, branch: head}})));
    }
}

fn pr_read(s: &mut Sim, pr: u64, head: &Sha) {
    pr_read_dest(s, pr, head, "master");
}

fn pr_read_dest(s: &mut Sim, pr: u64, head: &Sha, dest: &str) {
    let mut pr_item = open_pr(pr, head);
    pr_item.dest = dest.into();
    s.apply(Event::OpenPrsRead { project: "ex".into(), prs: vec![pr_item] });
    settle_fetch(s, "ex", &format!("feat-{pr}"), head);
}

fn branch_review(s: &mut Sim, branch: &str, head: &Sha) -> String {
    let asked = s.operator(json!({"review.branch": {"project": "web", "branch": branch, "difficulty": "3.5"}}));
    let rc = asked.unwrap()["review.branch"]["card"].as_str().unwrap().to_owned();
    settle_fetch(s, "web", branch, head);
    rc
}

fn make_candidate(s: &mut Sim, rc: &str, commit: &Sha, file_contents: Contents, changes: Contents) {
    let id = s.open_jobs(|p| matches!(p, Purpose::Candidate { card, .. } if card.as_str() == rc))[0].clone();
    let m = Made {
        cargo: false,
        diff_size: Some(DiffSize { lines: 5, files: 1 }),
        commit: Some(commit.clone()),
        tree: Some(format!("tree-{commit}")),
        contents: file_contents,
        conflicts: Vec::new(),
        into_pushed: false,
        review_changes: Some(changes),
    };
    s.end_job(&id, json!(m));
}

fn make_pr_candidate(s: &mut Sim, rc: &str, commit: &Sha) {
    let c = contents(commit.as_str(), &["src/a.rs"]);
    make_candidate(s, rc, commit, c.clone(), c);
}

fn mark_open_threads_readable(s: &mut Sim, card: &str) {
    let c = s.state.cards.get_mut(card).unwrap();
    for f in &mut c.review.as_deref_mut().unwrap().raised {
        if !f.resolved && f.comment.is_some() {
            f.thread = Some(Thread { replies: Vec::new(), resolved: None });
            f.thread_error = None;
        }
    }
}

fn pass_checks(s: &mut Sim, rc: &str, commit: &Sha, exit: i32, findings: &[Value]) {
    let check = s.open_jobs(|p| matches!(p, Purpose::TrainRun { card, checks: true, .. } if card.as_str() == rc));
    let at =
        Checkout { head: Some(commit.clone()), tree: Some(format!("tree-{commit}")), tracked_clean: true, clean: true };
    let checks = CheckRun {
        head: commit.clone(),
        exit: Some(exit),
        report: Some(json!({"status": exit, "findings": findings, "base": sha("base1"), "head": commit})),
        failure_output: None,
        folder_commit: "c1".into(),
        folder_dirty: false,
        located: findings.iter().map(|f| Ok(f["file"].as_str().unwrap_or("").to_owned())).collect(),
        folder_moved: false,
    };
    let run = FinalRun {
        head: commit.clone(),
        before: at.clone(),
        after: at,
        checks: Some(checks),
        ran: false,
        exit: None,
        output: String::new(),
        phase: None,
        install: None,
        failing: None,
        logs: Default::default(),
    };
    s.end_job(&check[0], json!(run));
}

fn finish_clone(s: &mut Sim, rc: &str, commit: &Sha) {
    let clone = s.open_jobs(|p| matches!(p, Purpose::Clone { card, .. } if card.as_str() == rc))[0].clone();
    s.end_job(&clone, json!({"at": commit}));
}

fn run_round(s: &mut Sim, rc: &str, findings: &[Value]) {
    let foreman = format!("{rc}/foreman");
    let spawn = json!({"spawn": {"card": rc, "role": "reviewer", "topic": "correctness", "task": "Check",
                                 "difficulty": "correctness=3.5"}});
    s.turn_sending(&foreman, &[spawn], reply("working", "Spawned"));
    let outcome = if findings.is_empty() { "review-pass" } else { "review-fail" };
    let mut verdict = reply(outcome, "The round");
    verdict["findings"] = json!(findings);
    s.turn(&format!("{rc}/reviewer-1"), verdict.clone());
    s.turn(&foreman, verdict);
}

fn one_finding() -> Vec<Value> {
    vec![json!({"file": "src/a.rs", "line": 10, "summary": FINDING, "proof": "proof"})]
}

fn comments(s: &Sim, card: &str) -> Vec<String> {
    let mut out: Vec<_> = s
        .actions()
        .into_iter()
        .filter_map(|a| match a.what {
            ActionWhat::Comment { card: c, body, .. } if c.as_str() == card => Some(body),
            _ => None,
        })
        .collect();
    out.sort();
    out
}

fn replies(s: &Sim, card: &str) -> Vec<String> {
    s.actions()
        .into_iter()
        .filter_map(|a| match a.what {
            ActionWhat::ReplyComment { card: c, body, .. } if c.as_str() == card => Some(body),
            _ => None,
        })
        .collect()
}

fn settle_comments(s: &mut Sim, card: &str) {
    let pending: Vec<_> = s
        .pending()
        .into_iter()
        .filter(|a| matches!(&a.what, ActionWhat::Comment { card: c, .. } if c.as_str() == card))
        .collect();
    for (next_id, a) in (9001u64..).zip(pending) {
        s.returned(&a.id, Ok(json!({"id": next_id})));
    }
}

fn journal_rows(s: &Sim, kind: &str, card: &str) -> Vec<Value> {
    s.journal.iter().filter(|(_, k, id, _)| k == kind && id.as_deref() == Some(card)).map(|r| r.3.clone()).collect()
}

fn operator_texts(s: &Sim, card: &str) -> Vec<String> {
    s.engine_to(card, "operator").into_iter().map(|m| m.text).collect()
}

fn assert_no_merge_instruction(texts: &[String]) {
    for t in texts {
        assert!(!t.contains("Merge the PR manually"), "{t}");
        assert!(!t.contains("Only your approval on"), "{t}");
    }
}

fn assert_stopped_pr(s: &Sim, head: &Sha, commit: &Sha) {
    let c = s.card(PR);
    assert!(c.checks_output.is_none(), "{:?}", c.checks_output);
    assert!(c.news.is_none(), "{:?}", c.news);
    let r = c.review.as_ref().unwrap();
    assert!(r.rounds.is_empty(), "{:?}", r.rounds);
    assert_eq!(r.finished.as_ref().map(|f| (f.clean, f.failed)), Some((false, true)));
    assert_eq!(journal_rows(s, "install.failed", PR), [json!({"head": head, "commit": commit, "exit": 1})]);
    assert!(journal_rows(s, "suite.result", PR).is_empty());
    let done = journal_rows(s, "entry.finished", PR);
    assert_eq!(done.len(), 1);
    assert_eq!((&done[0]["reviewed"], &done[0]["failed"]), (&json!(false), &json!(true)));
    let expected = format!("Install failed at {}.", head.short());
    assert_eq!(comments(s, PR), [expected]);
    let ops = operator_texts(s, PR);
    assert!(ops.iter().any(|t| t.contains("before checks") && t.contains("saying its install failed")), "{ops:?}");
    assert_no_merge_instruction(&ops);
}

fn sample_logs(card: &str) -> std::collections::BTreeMap<CardId, String> {
    [(CardId::new(card), format!("/m/clones/{card}/.git/mork/suite-logs/run-1.out"))].into_iter().collect()
}

#[test]
fn colleague_pr_checks_install_failure_with_no_suite_stops_before_checks() {
    for manual in [false, true] {
        let mut s = Sim::new();
        if manual {
            manual_forge(&mut s);
        }
        s.config.projects.get_mut("ex").unwrap().test.clear();
        let (h1, c1) = (sha("h1"), sha("c1"));
        pr_read(&mut s, 5603, &h1);
        make_pr_candidate(&mut s, PR, &c1);
        s.checks_install_failed_with_logs(PR, 1, sample_logs(PR));
        assert_stopped_pr(&s, &h1, &c1);
    }
}

#[test]
fn colleague_pr_checks_install_failure_ignores_remembered_pass() {
    let mut s = Sim::new();
    manual_forge(&mut s);
    let (h1, c1) = (sha("h1"), sha("c1"));
    s.state.passes.push(Pass { project: "ex".into(), tree: format!("tree-{c1}"), command: vec!["npm test".into()] });
    pr_read(&mut s, 5603, &h1);
    make_pr_candidate(&mut s, PR, &c1);
    s.checks_install_failed(PR, 1);
    assert_stopped_pr(&s, &h1, &c1);
    assert!(operator_texts(&s, PR).iter().all(|t| !t.contains("passed on this tree before")));
}

#[test]
fn colleague_pr_checks_install_failure_with_earlier_open_findings_posts_only_install_failed() {
    let mut s = Sim::new();
    manual_forge(&mut s);
    let (h1, h2, c1, c2) = (sha("h1"), sha("h2"), sha("c1"), sha("c2"));
    pr_read(&mut s, 5603, &h1);
    make_pr_candidate(&mut s, PR, &c1);
    pass_checks(&mut s, PR, &c1, 0, &[]);
    finish_clone(&mut s, PR, &c1);
    run_round(&mut s, PR, &one_finding());
    s.suite(PR, 0);
    settle_comments(&mut s, PR);

    pr_read(&mut s, 5603, &h2);
    mark_open_threads_readable(&mut s, PR);
    let ops_before = operator_texts(&s, PR).len();
    make_pr_candidate(&mut s, PR, &c2);
    s.checks_install_failed(PR, 1);

    let expected = format!("Install failed at {}.", h2.short());
    let bodies = comments(&s, PR);
    assert!(bodies.contains(&expected), "{bodies:?}");
    assert!(bodies.iter().all(|b| !b.contains(NO_FINDINGS)), "{bodies:?}");
    assert!(replies(&s, PR).is_empty(), "earlier open findings must not be re-posted");
    let c = s.card(PR);
    assert!(c.checks_output.is_none());
    assert_eq!(c.review.as_ref().unwrap().finished.as_ref().map(|f| (f.clean, f.failed)), Some((false, true)));
    let ops = &operator_texts(&s, PR)[ops_before..];
    assert!(ops.iter().any(|t| t.contains("before checks") && t.contains("saying its install failed")), "{ops:?}");
    assert_no_merge_instruction(ops);
}

#[test]
fn reused_settled_review_keeps_clean_result_and_reports_suite_install_failure() {
    for install_fails in [false, true] {
        let mut s = Sim::new();
        manual_forge(&mut s);
        let (h1, c1, c2) = (sha("h1"), sha("c1"), sha("c2"));
        pr_read(&mut s, 5603, &h1);
        make_pr_candidate(&mut s, PR, &c1);
        pass_checks(&mut s, PR, &c1, 0, &[]);
        finish_clone(&mut s, PR, &c1);
        run_round(&mut s, PR, &[]);
        s.suite(PR, 0);
        // Retarget while round 1's comment stays unsettled so the settled review is reused on the same head.
        // Use a new integrated commit/tree with identical PR file contents so the remembered suite pass doesn't skip the run.
        let ops_before = operator_texts(&s, PR).len();
        pr_read_dest(&mut s, 5603, &h1, "release");
        make_candidate(&mut s, PR, &c2, contents(c1.as_str(), &["src/a.rs"]), Contents::new());
        pass_checks(&mut s, PR, &c2, 0, &[]);
        assert_eq!(s.card(PR).review.as_ref().unwrap().rounds.len(), 1, "settled review asks no second round");
        assert!(matches!(s.card(PR).landing, Some(Landing::Test(ref k)) if k.checked));

        if install_fails {
            s.install_failed(PR, 1);
            let bodies = comments(&s, PR);
            assert_eq!(bodies.iter().filter(|b| b.as_str() == NO_FINDINGS).count(), 2, "{bodies:?}");
            assert!(bodies.contains(&format!("Install failed at {}.", h1.short())), "{bodies:?}");
            assert!(bodies.iter().all(|b| !b.contains("Tests failed")), "{bodies:?}");
            let ops = &operator_texts(&s, PR)[ops_before..];
            assert!(
                ops.iter().any(|t| t.contains("no findings") && t.contains("saying its install failed")),
                "{ops:?}"
            );
            assert_no_merge_instruction(ops);
        } else {
            s.suite(PR, 0);
            let ops = &operator_texts(&s, PR)[ops_before..];
            assert!(ops.iter().any(|t| t.contains("Merge the PR manually on Bitbucket.")), "{ops:?}");
        }
    }
}

#[test]
fn reused_retained_failed_review_keeps_open_findings_and_reports_suite_install_failure() {
    for install_fails in [false, true] {
        let mut s = Sim::new();
        manual_forge(&mut s);
        let (h1, h2, c1, c2) = (sha("h1"), sha("h2"), sha("c1"), sha("c2"));
        pr_read(&mut s, 5603, &h1);
        make_pr_candidate(&mut s, PR, &c1);
        pass_checks(&mut s, PR, &c1, 0, &[]);
        finish_clone(&mut s, PR, &c1);
        run_round(&mut s, PR, &one_finding());
        s.suite(PR, 0);
        settle_comments(&mut s, PR);

        pr_read(&mut s, 5603, &h2);
        mark_open_threads_readable(&mut s, PR);
        let ops_before = operator_texts(&s, PR).len();
        make_candidate(&mut s, PR, &c2, contents(c1.as_str(), &["src/a.rs"]), Contents::new());
        pass_checks(&mut s, PR, &c2, 0, &[]);
        assert_eq!(s.card(PR).review.as_ref().unwrap().rounds.len(), 1, "retained failed review asks no second round");
        assert!(matches!(s.card(PR).landing, Some(Landing::Test(ref k)) if k.checked));

        if install_fails {
            s.install_failed(PR, 1);
            let bodies = comments(&s, PR);
            assert!(bodies.contains(&format!("Install failed at {}.", h2.short())), "{bodies:?}");
            assert!(bodies.iter().all(|b| !b.contains("Tests failed") && !b.contains(NO_FINDINGS)), "{bodies:?}");
            let thread = replies(&s, PR);
            assert!(thread.iter().any(|b| b.contains(&format!("Still open at {}.", h2.short()))), "{thread:?}");
            let ops = &operator_texts(&s, PR)[ops_before..];
            assert!(
                ops.iter().any(|t| t.contains("has findings") && t.contains("beside one saying its install failed")),
                "{ops:?}"
            );
            assert_no_merge_instruction(ops);
        } else {
            s.suite(PR, 0);
            let thread = replies(&s, PR);
            assert!(thread.iter().any(|b| b.contains(&format!("Still open at {}.", h2.short()))), "{thread:?}");
            let ops = &operator_texts(&s, PR)[ops_before..];
            assert!(ops.iter().any(|t| t.contains("Merge the PR manually on Bitbucket.")), "{ops:?}");
        }
    }
}

#[test]
fn colleague_pr_suite_install_failure_waits_for_open_round_and_reports_install_failed() {
    for manual in [false, true] {
        for findings in [Vec::new(), one_finding()] {
            let mut s = Sim::new();
            if manual {
                manual_forge(&mut s);
            }
            let (h1, c1) = (sha("h1"), sha("c1"));
            pr_read(&mut s, 5603, &h1);
            make_pr_candidate(&mut s, PR, &c1);
            pass_checks(&mut s, PR, &c1, 0, &[]);
            s.install_failed_with_logs(PR, 1, sample_logs(PR));
            let card = s.card(PR);
            assert!(card.news.is_some(), "suite logs must populate Card.news before entries::finish");
            let Some(Landing::Review(ref k)) = card.landing else {
                panic!("expected Landing::Review while round waits");
            };
            assert!(k.install_failed && k.checked);
            let round_trip: Candidate = serde_json::from_str(&serde_json::to_string(k).unwrap()).unwrap();
            assert!(round_trip.install_failed);
            let mut clean = round_trip;
            clean.install_failed = false;
            assert!(!serde_json::to_string(&clean).unwrap().contains("install_failed"));

            finish_clone(&mut s, PR, &c1);
            run_round(&mut s, PR, &findings);
            assert!(s.card(PR).news.is_none());
            assert_eq!(journal_rows(&s, "install.failed", PR), [json!({"head": h1, "commit": c1, "exit": 1})]);
            assert!(journal_rows(&s, "suite.result", PR).is_empty());
            let bodies = comments(&s, PR);
            assert!(bodies.contains(&format!("Install failed at {}.", h1.short())), "{bodies:?}");
            assert!(bodies.iter().all(|b| !b.contains("Tests failed")), "{bodies:?}");
            if findings.is_empty() {
                assert!(bodies.iter().any(|b| b == NO_FINDINGS), "{bodies:?}");
            } else {
                assert!(bodies.iter().any(|b| b.contains(FINDING)), "{bodies:?}");
            }
            let ops = operator_texts(&s, PR);
            assert!(ops.iter().any(|t| t.contains("saying its install failed")), "{ops:?}");
            assert!(ops.iter().all(|t| !t.contains("saying its tests failed")), "{ops:?}");
            assert_no_merge_instruction(&ops);
        }
    }
}

#[test]
fn pipeline_view_shows_install_failed_while_waiting_on_open_round() {
    let mut s = Sim::new();
    s.through_brief("web-1", "web");
    s.built("web-1", "h1", "base1");
    s.checks("web-1", 0, &[]);
    s.candidate("web-1");
    s.install_failed("web-1", 1);
    let view = place(&s.state, "web-1", None, &Outside::default(), s.ctx());
    let pipeline = view.card.unwrap().pipeline;
    let verify = pipeline.iter().find(|st| st.label == "Verify").unwrap();
    assert!(verify.sub.as_deref().is_some_and(|sub| sub.contains("install failed")), "{verify:?}");
}

#[test]
fn colleague_branch_install_failures_and_non_install_regression() {
    let (h1, c1) = (sha("h1"), sha("c1"));
    // Checks-stage install failure stops before checks.
    let mut s = Sim::new();
    let rc = branch_review(&mut s, "feat", &h1);
    make_pr_candidate(&mut s, &rc, &c1);
    s.checks_install_failed(&rc, 1);
    let expected = format!("The run of branch feat failed before checks: its install on {} failed.", c1.short());
    assert!(operator_texts(&s, &rc).contains(&expected), "{:?}", operator_texts(&s, &rc));

    // Suite-stage install failure with clean round and with findings.
    for findings in [Vec::new(), one_finding()] {
        let mut s = Sim::new();
        let rc = branch_review(&mut s, "feat", &h1);
        make_pr_candidate(&mut s, &rc, &c1);
        pass_checks(&mut s, &rc, &c1, 0, &[]);
        finish_clone(&mut s, &rc, &c1);
        run_round(&mut s, &rc, &findings);
        s.install_failed(&rc, 1);
        let ops = operator_texts(&s, &rc);
        if findings.is_empty() {
            let want = format!("The review is clean, but its install on {} failed.", c1.short());
            assert!(ops.contains(&want), "{ops:?}");
        } else {
            let want = format!(
                "The review of branch feat failed, with 1 finding(s), and its install on {} failed:",
                c1.short()
            );
            assert!(ops.iter().any(|t| t.starts_with(&want)), "{ops:?}");
        }
    }

    // Non-install failed branch review keeps its existing wording.
    let mut s = Sim::new();
    let rc = branch_review(&mut s, "feat", &h1);
    make_pr_candidate(&mut s, &rc, &c1);
    pass_checks(&mut s, &rc, &c1, 0, &[]);
    finish_clone(&mut s, &rc, &c1);
    run_round(&mut s, &rc, &one_finding());
    s.suite(&rc, 0);
    let ops = operator_texts(&s, &rc);
    assert!(ops.iter().any(|t| t.starts_with("The review of branch feat failed, with 1 finding(s):")), "{ops:?}");
}

#[test]
fn our_own_pr_install_failures_report_only_to_builder() {
    for suite_stage in [false, true] {
        let mut s = Sim::new();
        s.through_brief("ex-1", "ex");
        s.state.cards.get_mut("ex-1").unwrap().pr = Some(5603);
        let (h1, c1) = (sha("h1"), sha("c1"));
        pr_read(&mut s, 5603, &h1);
        make_pr_candidate(&mut s, PR, &c1);
        if suite_stage {
            pass_checks(&mut s, PR, &c1, 0, &[]);
            finish_clone(&mut s, PR, &c1);
            run_round(&mut s, PR, &[]);
            s.install_failed_with_logs(PR, 1, sample_logs("ex-1"));
            assert_eq!(comments(&s, PR), [format!("Review started on {}.", h1.short())]);
        } else {
            s.checks_install_failed_with_logs(PR, 1, sample_logs("ex-1"));
            assert!(comments(&s, PR).is_empty(), "{:?}", comments(&s, PR));
        }
        assert!(operator_texts(&s, PR).is_empty(), "{:?}", operator_texts(&s, PR));
        assert!(s.card(PR).news.is_none());
        let builder_msgs = s.engine_to("ex-1", "builder");
        assert!(builder_msgs.iter().any(|m| m.text.contains("The install failed (exit 1):")), "{builder_msgs:?}");
    }
}

#[test]
fn infrastructure_install_exits_hold_review_entry() {
    for exit in [127, 42] {
        for suite_stage in [false, true] {
            let mut s = Sim::new();
            s.config.projects.get_mut("ex").unwrap().infra_exits = vec![42];
            let (h1, c1) = (sha("h1"), sha("c1"));
            pr_read(&mut s, 5603, &h1);
            make_pr_candidate(&mut s, PR, &c1);
            if suite_stage {
                pass_checks(&mut s, PR, &c1, 0, &[]);
                s.install_failed(PR, exit);
            } else {
                s.checks_install_failed(PR, exit);
            }
            let held: Vec<_> = s.state.asks.values().filter(|a| a.open && a.kind == AskKind::Error).collect();
            assert!(!held.is_empty(), "exit {exit} suite_stage={suite_stage} should hold");
            assert!(journal_rows(&s, "install.failed", PR).is_empty());
            assert!(journal_rows(&s, "entry.finished", PR).is_empty());
            assert!(matches!(s.card(PR).landing, Some(Landing::Test(ref k)) if !k.install_failed));
        }
    }
}

#[test]
fn ordinary_check_findings_on_review_entry_still_enter_checked_and_finish_clean() {
    for remember_pass in [false, true] {
        let mut s = Sim::new();
        let (h1, c1) = (sha("h1"), sha("c1"));
        if remember_pass {
            s.state.passes.push(Pass {
                project: "ex".into(),
                tree: format!("tree-{c1}"),
                command: vec!["npm test".into()],
            });
        } else {
            s.config.projects.get_mut("ex").unwrap().test.clear();
        }
        pr_read(&mut s, 5603, &h1);
        make_pr_candidate(&mut s, PR, &c1);
        let check_finding = json!({"file": "src/a.rs", "line": 4, "rule": "lint", "message": "warn"});
        pass_checks(&mut s, PR, &c1, 1, &[check_finding]);
        let c = s.card(PR);
        assert!(c.checks_output.as_deref().is_some_and(|out| out.contains("src/a.rs")), "{:?}", c.checks_output);
        finish_clone(&mut s, PR, &c1);
        let asked = s.engine_to(PR, "foreman").into_iter().rfind(|m| m.headline.starts_with("Review round 1")).unwrap();
        assert!(asked.text.contains("src/a.rs"), "{}", asked.text);
        run_round(&mut s, PR, &[]);
        assert_eq!(
            s.card(PR).review.as_ref().unwrap().finished.as_ref().map(|f| (f.clean, f.failed)),
            Some((true, false))
        );
        assert!(comments(&s, PR).iter().any(|b| b == NO_FINDINGS));
    }
}

// fac-847: an outside PR or branch review on Mork's own project runs its suite walled alone, never outside the wall.

// why: test code: a failed unwrap is the test failing.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::{Sim, contents, reply, sha};
use mork_core::decide::{Event, JobEnd, SessionSeen};
use mork_core::reviews::results::NO_FINDINGS;
use mork_types::action::ActionWhat;
use mork_types::card::Landing;
use mork_types::lease::Pass;
use mork_types::review::DiffSize;
use mork_types::state::Sender;
use mork_types::work::{CheckRun, Checkout, FinalRun, Made, OpenPr, Purpose};
use mork_types::{AgentKey, CardId, ProjectId, Sha};
use serde_json::{Value, json};

const PR: &str = "pr-ex-5603";
const SKIPPED: &str = "host wall tests were skipped";
const CLEAN_WALLED: &str =
    "No findings.\n\nWalled suite passed; host wall tests were skipped for outside PR verification.";

fn sim_on(project: &str) -> Sim {
    let mut s = Sim::new();
    s.config.mork.project = Some(ProjectId::new(project));
    s
}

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

// Every pending fetch of `project` reads `head` at `branch` on base1.
fn settle_fetch(s: &mut Sim, project: &str, branch: &str, head: &Sha) {
    let of = |w: &ActionWhat| matches!(w, ActionWhat::Fetch { project: p, .. } if p == project);
    for a in s.pending().into_iter().filter(|a| of(&a.what)) {
        let base = sha("base1");
        s.returned(&a.id, Ok(json!({"base_tip": base, "tips": {"master": base, branch: head}})));
    }
}

// PR `pr` on `ex` read open at `head`: its automatic review card starts and fetches it.
fn pr_read(s: &mut Sim, pr: u64, head: &Sha) {
    s.apply(Event::OpenPrsRead { project: "ex".into(), prs: vec![open_pr(pr, head)] });
    settle_fetch(s, "ex", &format!("feat-{pr}"), head);
}

// The operator's review of `branch` on `web`, its fetch reading `head`: its card.
fn branch_review(s: &mut Sim, branch: &str, head: &Sha) -> String {
    let asked = s.operator(json!({"review.branch": {"project": "web", "branch": branch, "difficulty": "3.5"}}));
    let rc = asked.unwrap()["review.branch"]["card"].as_str().unwrap().to_owned();
    settle_fetch(s, "web", branch, head);
    rc
}

fn candidate_job(s: &mut Sim, rc: &str) -> mork_types::JobId {
    s.open_jobs(|p| matches!(p, Purpose::Candidate { card, .. } if card.as_str() == rc))[0].clone()
}

fn made(commit: &Sha, cargo: bool) -> Value {
    json!(Made {
        cargo,
        diff_size: Some(DiffSize { lines: 5, files: 1 }),
        commit: Some(commit.clone()),
        tree: Some(format!("tree-{commit}")),
        contents: contents(commit.as_str(), &["src/a.rs"]),
        conflicts: Vec::new(),
        into_pushed: false,
        review_changes: Some(contents(commit.as_str(), &["src/a.rs"])),
    })
}

// The entry's candidate made at `commit` in tree `tree-<commit>`, its checks passed and its review clone made.
fn prepared(s: &mut Sim, rc: &str, commit: &Sha) {
    let id = candidate_job(s, rc);
    let tree = format!("tree-{commit}");
    s.end_job(&id, made(commit, true));
    let check = s.open_jobs(|p| matches!(p, Purpose::TrainRun { card, checks: true, .. } if card.as_str() == rc));
    if mork_core::queue::runs::outside_review(&s.state, &s.card(rc)) {
        assert!(matches!(s.purpose(&check[0]), Purpose::TrainRun { cargo_target: None, .. }));
    }
    let at = Checkout { head: Some(commit.clone()), tree: Some(tree), tracked_clean: true, clean: true };
    let checks = CheckRun {
        head: commit.clone(),
        exit: Some(0),
        report: Some(json!({"status": 0, "findings": [], "base": sha("base1"), "head": commit})),
        failure_output: None,
        folder_commit: "c1".into(),
        folder_dirty: false,
        located: Vec::new(),
        folder_moved: false,
    };
    s.end_job(&check[0], json!(run(commit, at, Some(checks), None)));
    let clone = s.open_jobs(|p| matches!(p, Purpose::Clone { card, .. } if card.as_str() == rc))[0].clone();
    s.end_job(&clone, json!({"at": commit}));
}

fn run(commit: &Sha, at: Checkout, checks: Option<CheckRun>, phase: Option<&str>) -> FinalRun {
    FinalRun {
        head: commit.clone(),
        before: at.clone(),
        after: at,
        checks,
        ran: true,
        exit: Some(0),
        output: String::new(),
        phase: phase.map(str::to_owned),
        install: None,
        failing: None,
        logs: Default::default(),
    }
}

// The entry's round: its foreman tasks one reviewer, which reports `findings`, or passes, and the foreman agrees.
fn round(s: &mut Sim, rc: &str, findings: &[Value]) {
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

fn unwalled_owed(s: &mut Sim, card: &str) -> bool {
    !s.open_jobs(|p| matches!(p, Purpose::TrainRun { card: c, unwalled: true, .. } if c.as_str() == card)).is_empty()
}

// The wall tests its walled phase recorded pass outside every wall.
fn walls_pass(s: &mut Sim, card: &str) {
    let ids = s.open_jobs(|p| matches!(p, Purpose::TrainRun { card: c, unwalled: true, .. } if c.as_str() == card));
    assert_eq!(ids.len(), 1, "{card} owes no run outside the wall; jobs {:?}", s.pending_jobs());
    let Purpose::TrainRun { commit, .. } = s.purpose(&ids[0]) else { panic!("not a train run") };
    let Some(Landing::Test(k) | Landing::Review(k)) = s.card(card).landing else { panic!("{card} isn't under test") };
    let at = Checkout { head: Some(commit.clone()), tree: k.tree, tracked_clean: true, clean: true };
    s.end_job(&ids[0], json!(run(&commit, at, None, Some("unwalled"))));
    s.settle_actions();
}

#[test]
fn resuming_cut_wall_tests_recreates_the_candidate_and_keeps_its_failed_review() {
    let card = "web-1";
    let mut s = sim_on("web");
    s.through_brief(card, "web");
    s.built(card, "h1", "base1");
    s.checks(card, 0, &[]);
    s.candidate(card);
    s.round_asked(card);
    s.suite(card, 0);

    let host = s.open_jobs(|p| matches!(p, Purpose::TrainRun { unwalled: true, .. }))[0].clone();
    let Purpose::TrainRun { test, .. } = s.purpose(&host) else { panic!("no host run") };
    let Some(Landing::Test(before)) = s.card(card).landing else { panic!("no candidate under test") };
    s.apply(Event::JobEnded { id: host, end: JobEnd::Cut { session: SessionSeen::default() } });
    s.action_of(|w| matches!(w, ActionWhat::RemoveTrain { clone, .. } if *clone == before.clone));
    s.settle_actions();
    s.round_ends(card, &[], &[json!({"file":"src/a.rs","line":3,"summary":"Bug","proof":"Proof"})]);
    s.proofs_copied();
    assert!(s.card(card).triage.is_none());
    s.config.projects.get_mut("web").unwrap().test = "changed suite command".into();

    s.operator(json!({"resume": {"card": card}})).unwrap();
    s.settle_actions();
    let [rebuild] = s.open_jobs(|p| matches!(p, Purpose::Candidate { .. })).try_into().unwrap();
    let Purpose::Candidate { head, clone, pushed, .. } = s.purpose(&rebuild) else { panic!("no rebuild") };
    assert_eq!(Some(head.clone()), before.commit);
    assert_ne!(clone, before.clone);
    assert!(pushed.is_none());
    assert!(s.open_jobs(|p| matches!(p, Purpose::TrainRun { .. })).is_empty());

    s.candidate(card);
    let [retry] = s.open_jobs(|p| matches!(p, Purpose::TrainRun { .. })).try_into().unwrap();
    let Purpose::TrainRun { commit, clone: retry_clone, checks, test: retry_test, unwalled, .. } = s.purpose(&retry)
    else {
        panic!("no suite retry")
    };
    assert_eq!((commit, retry_clone, checks, retry_test, unwalled), (head, clone, false, test, false));
    let Some(Landing::Test(after)) = s.card(card).landing else { panic!("no candidate after rebuild") };
    assert_eq!((after.at, after.queue), (before.at, before.queue));
    assert!(after.round.is_some());
    s.suite(card, 0);
    assert!(s.card(card).triage.is_none());
    walls_pass(&mut s, card);
    assert!(s.card(card).triage.is_none(), "an ordinary failed round opens no triage");
    s.imported(card);
    let fix = s.engine_to(card, "builder").pop().unwrap();
    assert!(fix.text.contains("Review round 1") && fix.text.contains("src/a.rs:3: Bug"), "{}", fix.text);
}

fn suite_rows(s: &Sim, card: &str) -> Vec<Value> {
    let of = |(_, kind, id, _): &&(i64, String, Option<String>, Value)| {
        kind == "suite.result" && id.as_deref() == Some(card)
    };
    s.journal.iter().filter(of).map(|row| row.3.clone()).collect()
}

// The commands passes are remembered under for `tree`.
fn passes(s: &Sim, tree: &str) -> Vec<Vec<String>> {
    s.state.passes.iter().filter(|x| x.tree == tree).map(|x| x.command.clone()).collect()
}

// How many of the engine's messages to the operator in the card's room say `words`.
fn told(s: &Sim, card: &str, words: &str) -> usize {
    s.engine_to(card, "operator").iter().filter(|m| m.text.contains(words)).count()
}

fn comments(s: &Sim, card: &str) -> Vec<String> {
    let body = |w: ActionWhat| match w {
        ActionWhat::Comment { card: c, body, .. } if c.as_str() == card => Some(body),
        _ => None,
    };
    let mut bodies: Vec<_> = s.actions().into_iter().filter_map(|a| body(a.what)).collect();
    bodies.sort();
    bodies
}

// A full card on `web` at h1, its round passed and both its suite's phases run: what its new pass is remembered under.
fn full_card_passes(s: &mut Sim) -> Vec<String> {
    let tree = format!("tree-{}", sha("h1"));
    let before = passes(s, &tree);
    s.through_brief("web-1", "web");
    s.built("web-1", "h1", "base1");
    s.checks("web-1", 0, &[]);
    s.candidate("web-1");
    s.round_asked("web-1");
    s.round_ends("web-1", &[], &[]);
    s.suite("web-1", 0);
    walls_pass(s, "web-1");
    let rows = suite_rows(s, "web-1");
    assert_eq!(rows.len(), 1, "one result for both phases: {rows:?}");
    assert_eq!(rows[0]["phases"], json!(["walled", "unwalled"]));
    assert!(rows[0].get("walled_only").is_none(), "{rows:?}");
    passes(s, &tree).into_iter().find(|c| !before.contains(c)).unwrap()
}

#[test]
fn a_colleagues_clean_pr_runs_walled_alone_and_says_so() {
    let mut s = sim_on("ex");
    let c1 = sha("c1");
    pr_read(&mut s, 5603, &sha("h1"));
    prepared(&mut s, PR, &c1);
    round(&mut s, PR, &[]);
    s.suite(PR, 0);
    assert!(!unwalled_owed(&mut s, PR), "an outside PR's suite never runs outside the wall");
    let rows = suite_rows(&s, PR);
    assert_eq!(rows.len(), 1);
    assert_eq!((&rows[0]["phases"], &rows[0]["walled_only"]), (&json!(["walled"]), &json!(true)));
    let kept = passes(&s, &format!("tree-{c1}"));
    assert!(kept.len() == 1 && kept[0].len() == 2 && kept[0][0] == "npm test", "{kept:?}");
    assert_eq!(comments(&s, PR), [CLEAN_WALLED, "Review started on 6831000."]);
    assert_eq!(told(&s, PR, SKIPPED), 1, "{:?}", s.engine_to(PR, "operator"));
}

#[test]
fn a_colleagues_pr_round_leaves_out_the_not_converging_clause() {
    let mut s = sim_on("ex");
    pr_read(&mut s, 5603, &sha("h1"));
    prepared(&mut s, PR, &sha("c1"));
    let asked = s.engine_to(PR, "foreman").into_iter().rfind(|m| m.headline.starts_with("Review round 1")).unwrap();
    assert!(asked.text.contains("Findings and a clean verdict are normal results"), "{}", asked.text);
    assert!(!asked.text.contains("isn't converging"), "{}", asked.text);
}

#[test]
fn a_colleagues_pr_with_findings_gets_no_walled_comment_beside_them() {
    let mut s = sim_on("ex");
    pr_read(&mut s, 5603, &sha("h1"));
    prepared(&mut s, PR, &sha("c1"));
    round(&mut s, PR, &[json!({"file": "src/a.rs", "line": 10, "summary": "bug in a", "proof": "proof"})]);
    s.suite(PR, 0);
    assert!(!unwalled_owed(&mut s, PR));
    assert_eq!(suite_rows(&s, PR)[0]["walled_only"], json!(true));
    let bodies = comments(&s, PR);
    assert!(bodies.iter().any(|b| b.contains("bug in a")), "its finding is posted: {bodies:?}");
    assert!(bodies.iter().all(|b| b != NO_FINDINGS && !b.contains("Walled suite passed")), "{bodies:?}");
    assert_eq!(told(&s, PR, SKIPPED), 1, "{:?}", s.engine_to(PR, "operator"));
}

#[test]
fn a_branch_review_runs_walled_alone_and_tells_the_operator_once() {
    let mut s = sim_on("web");
    let rc = branch_review(&mut s, "feat", &sha("h1"));
    prepared(&mut s, &rc, &sha("c1"));
    round(&mut s, &rc, &[]);
    s.suite(&rc, 0);
    assert!(!unwalled_owed(&mut s, &rc), "a branch review's suite never runs outside the wall");
    let rows = suite_rows(&s, &rc);
    assert_eq!((&rows[0]["phases"], &rows[0]["walled_only"]), (&json!(["walled"]), &json!(true)));
    assert!(comments(&s, &rc).is_empty());
    assert_eq!(told(&s, &rc, SKIPPED), 1, "{:?}", s.engine_to(&rc, "operator"));
}

// The entry's walled suite fails, its whole log copied to `log` in its clone.
fn suite_fails(s: &mut Sim, card: &str, log: &str) {
    let ids = s.open_jobs(
        |p| matches!(p, Purpose::TrainRun { card: c, checks: false, unwalled: false, .. } if c.as_str() == card),
    );
    let Purpose::TrainRun { commit, .. } = s.purpose(&ids[0]) else { panic!("not a train run") };
    let Some(Landing::Test(k) | Landing::Review(k)) = s.card(card).landing else { panic!("{card} isn't under test") };
    let at = Checkout { head: Some(commit.clone()), tree: k.tree, tracked_clean: true, clean: true };
    let mut failed = run(&commit, at, None, Some("walled"));
    failed.exit = Some(1);
    failed.output = "SUITE-OUTPUT exit 1\nThe full log: /tmp/raw.log".into();
    failed.logs = [(CardId::new(card), log.to_owned())].into_iter().collect();
    s.end_job(&ids[0], json!(failed));
    s.settle_actions();
}

// fac-875: the operator reads a failed suite's log on the host, where seats name it from their clone's root.
#[test]
fn a_failed_suite_tells_the_operator_its_logs_host_path() {
    let mut s = sim_on("web");
    let rc = branch_review(&mut s, "feat", &sha("h1"));
    prepared(&mut s, &rc, &sha("c1"));
    round(&mut s, &rc, &[]);
    let log = format!("/m/clones/{rc}/.git/mork/suite-logs/run-1.out");
    suite_fails(&mut s, &rc, &log);
    let said = s.engine_to(&rc, "operator");
    let pointer = format!("The full log: {log}");
    assert!(said.iter().any(|m| m.text.lines().any(|l| l == pointer)), "{said:?}");
    assert!(said.iter().all(|m| !m.text.contains("in your clone")), "{said:?}");
}

#[test]
fn a_walled_only_pass_never_stands_for_a_full_cards_two_phases() {
    let mut s = sim_on("web");
    let h1 = sha("h1");
    let rc = branch_review(&mut s, "feat", &h1);
    prepared(&mut s, &rc, &h1);
    round(&mut s, &rc, &[]);
    s.suite(&rc, 0);
    let tree = format!("tree-{h1}");
    let walled_only = passes(&s, &tree);
    assert_eq!(walled_only.len(), 1, "{walled_only:?}");
    // Its walled phase runs again on the same tree, then its wall tests outside every wall.
    let full = full_card_passes(&mut s);
    assert_eq!(passes(&s, &tree), vec![walled_only[0].clone(), full]);
}

#[test]
fn a_full_pass_serves_a_later_outside_pr_without_skipping_anything() {
    let full = full_card_passes(&mut sim_on("web"));
    let mut s = sim_on("ex");
    let c1 = sha("c1");
    s.state.passes.push(Pass { project: "ex".into(), tree: format!("tree-{c1}"), command: full });
    pr_read(&mut s, 5603, &sha("h1"));
    prepared(&mut s, PR, &c1);
    round(&mut s, PR, &[]);
    s.settle_actions();
    assert!(s.open_jobs(|p| matches!(p, Purpose::TrainRun { test: Some(_), .. })).is_empty(), "no suite runs");
    assert_eq!(told(&s, PR, "The suite passed on this tree before"), 1);
    assert!(!matches!(s.card(PR).landing, Some(Landing::Test(k) | Landing::Review(k)) if k.walled_only));
    assert_eq!(comments(&s, PR), [NO_FINDINGS, "Review started on 6831000."]);
    assert_eq!(told(&s, PR, SKIPPED), 0, "{:?}", s.engine_to(PR, "operator"));
}

#[test]
fn a_walled_only_pass_serves_a_second_outside_pr_and_still_says_so() {
    let mut s = sim_on("ex");
    let c1 = sha("c1");
    pr_read(&mut s, 5603, &sha("h1"));
    prepared(&mut s, PR, &c1);
    round(&mut s, PR, &[]);
    s.suite(PR, 0);
    let second = "pr-ex-5604";
    pr_read(&mut s, 5604, &sha("h2"));
    prepared(&mut s, second, &c1);
    round(&mut s, second, &[]);
    s.settle_actions();
    assert!(s.open_jobs(|p| matches!(p, Purpose::TrainRun { test: Some(_), .. })).is_empty(), "no suite runs");
    assert_eq!(told(&s, second, "Only the suite's walled phase passed on this tree before"), 1);
    assert_eq!(comments(&s, second), [CLEAN_WALLED, "Review started on 6832000."]);
    let report = "The suite's walled phase alone ran and passed";
    assert_eq!(told(&s, second, report), 1, "{:?}", s.engine_to(second, "operator"));
}

#[test]
fn our_cards_pr_still_runs_both_phases() {
    let mut s = sim_on("ex");
    s.through_brief("ex-1", "ex");
    s.state.cards.get_mut(&CardId::new("ex-1")).unwrap().pr = Some(5603);
    pr_read(&mut s, 5603, &sha("h1"));
    prepared(&mut s, PR, &sha("c1"));
    round(&mut s, PR, &[]);
    s.suite(PR, 0);
    assert!(unwalled_owed(&mut s, PR), "our PR's wall tests still run outside every wall");
    walls_pass(&mut s, PR);
    let rows = suite_rows(&s, PR);
    assert_eq!(rows[0]["phases"], json!(["walled", "unwalled"]));
    assert!(rows[0].get("walled_only").is_none());
}

fn train_of(card: &str) -> impl Fn(&Purpose) -> bool + '_ {
    move |w| matches!(w, Purpose::TrainRun { card: c, .. } if c == card)
}

fn assert_cargo_wait(s: &Sim, card: &str) {
    assert!(s.card(card).gates.slot_wait.as_ref().is_some_and(train_of(card)), "{card} should wait");
    assert!(!s.state.owed_work.values().any(train_of(card)), "{card} should not dispatch yet");
}

#[test]
fn rust_suite_waits_without_a_lease_and_non_rust_suite_can_use_it() {
    let mut s = sim_on("web");
    s.config.projects.get_mut("web").unwrap().slots = 2;
    s.config.mork.max_test_runs = 2;
    for (card, head, cargo) in [("web-1", "h1", true), ("web-2", "h2", true), ("web-3", "h3", false)] {
        s.through_brief(card, "web");
        s.built(card, head, "base1");
        s.checks(card, 0, &[]);
        let candidate = candidate_job(&mut s, card);
        s.end_job(&candidate, made(&sha(head), cargo));
    }

    assert_cargo_wait(&s, "web-2");
    assert!(!s.state.leases.contains_key("engine-web-2"));
    assert!(s.state.leases.contains_key("engine-web-3"));
    let first = s.open_jobs(train_of("web-1"))[0].clone();
    assert!(s.open_jobs(train_of("web-2")).is_empty());
    let cold = s.open_jobs(train_of("web-3"))[0].clone();
    assert!(matches!(s.purpose(&cold), Purpose::TrainRun { cargo_target: None, .. }));

    s.apply(Event::JobEnded { id: first, end: JobEnd::Failed { words: "run failed".into() } });
    assert!(s.card("web-2").gates.slot_wait.is_none());
    assert!(s.state.leases.contains_key("engine-web-2"));
    assert_eq!(s.open_jobs(train_of("web-2")).len(), 1);
}

// fac-970: a run given up before its job is recorded ends no job, so giving it up frees its lease.
#[test]
fn a_candidate_given_up_before_its_run_is_recorded_frees_its_lease_without_a_cargo_target() {
    let mut s = sim_on("web");
    s.through_brief("web-1", "web");
    s.built("web-1", "h1", "base1");
    s.checks("web-1", 0, &[]);
    let candidate = candidate_job(&mut s, "web-1");
    s.end_job(&candidate, made(&sha("h1"), false));
    assert!(s.state.owed_work.values().any(|w| matches!(w, Purpose::TrainRun { cargo_target: None, .. })));
    assert!(!s.state.jobs.values().any(|j| j.purpose.as_ref().is_some_and(train_of("web-1"))), "its run is recorded");
    assert!(s.state.leases.contains_key("engine-web-1"));

    s.operator(json!({"brief": {"card": "web-1"}})).unwrap();
    assert!(!s.state.owed_work.values().any(train_of("web-1")));
    assert!(!s.state.leases.contains_key("engine-web-1"), "the run given up keeps its card's slot");
    let builder = Sender::Agent(AgentKey::new("web-1/builder"));
    let run = json!({"test.lease": {"kind": "run", "command": ["cargo", "test"]}});
    assert!(s.cmd(builder, run).unwrap()["lease"]["id"].is_string());
}

fn rust_pr_candidates(s: &mut Sim, entries: [(&str, u64, &str); 3]) {
    for (owner, pr, _) in entries {
        s.through_brief(owner, "ex");
        s.state.cards.get_mut(owner).unwrap().pr = Some(pr);
        pr_read(s, pr, &sha("h1"));
    }
    let candidates = entries.map(|(_, _, card)| candidate_job(s, card));
    for (candidate, commit) in candidates.iter().zip(["c1", "c2", "c3"]) {
        s.end_job(candidate, made(&sha(commit), true));
    }
}

#[test]
fn rust_pr_checks_wait_for_owed_work_and_for_a_stopped_job_to_settle() {
    let mut s = sim_on("ex");
    let second = "pr-ex-5604";
    let third = "pr-ex-5605";
    rust_pr_candidates(&mut s, [("ex-1", 5603, PR), ("ex-2", 5604, second), ("ex-3", 5605, third)]);
    assert!(s.state.owed_work.values().any(train_of(PR)));
    assert_cargo_wait(&s, second);
    assert_cargo_wait(&s, third);

    let first = s.open_jobs(train_of(PR))[0].clone();
    s.operator(json!({"stop": {"card": PR}})).unwrap();
    assert!(s.state.jobs[&first].stop_requested);
    assert!(s.open_jobs(train_of(second)).is_empty());
    assert!(s.state.leases.is_empty());

    s.apply(Event::JobEnded { id: first, end: JobEnd::Stopped });
    let (started, waiting) = if s.card(second).gates.slot_wait.is_none() { (second, third) } else { (third, second) };
    assert_cargo_wait(&s, waiting);
    assert!(s.state.owed_work.values().any(train_of(started)));

    let owner = if waiting == second { "ex-2" } else { "ex-3" };
    s.state.cards.get_mut(owner).unwrap().pr = None;
    s.operator(json!({"stop": {"card": started}})).unwrap();
    assert!(s.card(waiting).gates.slot_wait.is_none());
    let purpose = s.state.owed_work.values().find(|w| train_of(waiting)(w)).unwrap();
    assert!(matches!(purpose, Purpose::TrainRun { cargo_target: None, .. }));
    assert!(s.state.owed_work.values().all(|w| !train_of(started)(w)));
    assert!(s.state.leases.is_empty());
}

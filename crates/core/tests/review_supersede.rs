// fac-570: a review round is not superseded by its own commit or head, so a reviewer's resolve in that round succeeds.

// why: test code: a failed unwrap is the test failing.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::{Sim, contents, reply, sha};
use mork_core::decide::{Event, Intent, JobEnd, SessionSeen};
use mork_types::action::ActionWhat;
use mork_types::card::{Landing, Stage};
use mork_types::config::{Cli, Effort, OPUS, SOL, Wall};
use mork_types::review::{DiffSize, Review, Verdict};
use mork_types::state::{Sender, Settlement};
use mork_types::work::{CheckRun, Checkout, FinalRun, Made, OpenPr, Purpose};
use mork_types::{AgentKey, CardId, JobId, Sha};
use serde_json::{Value, json};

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

fn finding(file: &str, line: i64, summary: &str) -> Value {
    json!({"file": file, "line": line, "summary": summary, "proof": "proof"})
}

fn verdict_reply(outcome: &str, headline: &str, findings: Vec<Value>) -> Value {
    let mut r = reply(outcome, headline);
    r["findings"] = json!(findings);
    r
}

fn finish_turn(sim: &mut Sim, id: JobId, reply: Value) {
    let session = SessionSeen { started: true, ..SessionSeen::default() };
    sim.apply(Event::JobEnded { id, end: JobEnd::Finished { reply: Ok(reply), session } });
}

fn settle_fetch(sim: &mut Sim, project: &str, branch: &str, head: &Sha, base: &str) {
    let fetches: Vec<_> = sim
        .pending()
        .into_iter()
        .filter(|a| matches!(&a.what, ActionWhat::Fetch { project: p, .. } if p == project))
        .collect();
    for a in fetches {
        let base_sha = sha(base);
        let result = json!({"base_tip": base_sha, "tips": {"master": base_sha, branch: head}});
        sim.returned(&a.id, Ok(result));
    }
}

fn train_checks(sim: &mut Sim, card: &str, commit: &Sha, tree: &str, findings: &[Value]) {
    let check = sim.open_jobs(|p| matches!(p, Purpose::TrainRun { card: c, checks: true, .. } if c.as_str() == card))
        [0]
    .clone();
    let at = Checkout { head: Some(commit.clone()), tree: Some(tree.into()), tracked_clean: true, clean: true };
    let status = i32::from(!findings.is_empty());
    let run = FinalRun {
        head: commit.clone(),
        before: at.clone(),
        after: at,
        checks: Some(CheckRun {
            head: commit.clone(),
            exit: Some(status),
            report: Some(json!({"status": status, "findings": findings, "base": sha("base1"), "head": commit})),
            failure_output: None,
            folder_commit: "c1".into(),
            folder_dirty: false,
            located: findings.iter().map(|f| Ok(f["file"].as_str().unwrap().to_owned())).collect(),
            folder_moved: false,
        }),
        ran: true,
        exit: Some(0),
        output: String::new(),
        phase: None,
        install: None,
        failing: None,
        logs: Default::default(),
    };
    sim.end_job(&check, json!(run));
}

fn drive_entry_to_round(sim: &mut Sim, rc: &str, commit: &Sha, files: &[&str]) {
    prepare_entry_round(sim, rc, commit, files);
}

fn prepare_entry_round(sim: &mut Sim, rc: &str, commit: &Sha, files: &[&str]) {
    let id = sim.open_jobs(|p| matches!(p, Purpose::Candidate { card, .. } if card.as_str() == rc))[0].clone();
    let tree = format!("tree-{commit}");
    let made = Made {
        cargo: false,
        diff_size: Some(DiffSize { lines: 57, files: files.len() as u64 }),
        commit: Some(commit.clone()),
        tree: Some(tree.clone()),
        contents: contents(commit.as_str(), files),
        conflicts: Vec::new(),
        into_pushed: false,
        review_changes: Some(contents(commit.as_str(), files)),
    };
    sim.end_job(&id, serde_json::to_value(made).unwrap());
    train_checks(sim, rc, commit, &tree, &[]);
    let clone = sim.open_jobs(|p| matches!(p, Purpose::Clone { card, .. } if card.as_str() == rc))[0].clone();
    sim.end_job(&clone, json!({"at": commit}));
}

#[test]
fn a_pr_start_comment_is_queued_once_when_the_checkout_is_ready() {
    let mut sim = Sim::new();
    sim.config.projects.get_mut("ex").unwrap().install = Some("install".into());
    let head = Sha::new("abcdef1234567890abcdef1234567890abcdef12");
    sim.apply(Event::OpenPrsRead { project: "ex".into(), prs: vec![open_pr(5603, &head)] });
    settle_fetch(&mut sim, "ex", "feat-5603", &head, "base1");
    prepare_entry_round(&mut sim, "pr-ex-5603", &sha("candidate"), &["src/a.rs"]);
    assert!(!sim.has_action(|w| matches!(w, ActionWhat::Comment { .. })));

    let install = |p: &Purpose| matches!(p, Purpose::Install { cloned: Some(_), .. });
    let job = sim.open_jobs(install)[0].clone();
    let purpose = sim.purpose(&job);
    sim.end_job(&job, json!({}));
    sim.intents.push(Intent::StartJob { purpose });
    sim.answer_job("duplicate install completion", install, json!({}));

    let comments: Vec<_> = sim
        .actions()
        .into_iter()
        .filter_map(|a| match a.what {
            ActionWhat::Comment { pr, file, line, body, source, .. } => Some((pr, file, line, body, source)),
            _ => None,
        })
        .collect();
    assert_eq!(comments, [(5603, String::new(), 0, "Review started on abcdef1.".into(), None)]);
}

#[test]
fn automatic_pr_review_reopens_with_its_kept_foreman() {
    const CARD: &str = "pr-ex-5603";
    const FOREMAN: &str = "pr-ex-5603/foreman";
    let mut sim = Sim::new();
    let (first, second) = (sha("h1"), sha("h2"));
    sim.apply(Event::OpenPrsRead { project: "ex".into(), prs: vec![open_pr(5603, &first)] });
    settle_fetch(&mut sim, "ex", "feat-5603", &first, "base1");
    drive_entry_to_round(&mut sim, CARD, &sha("c1"), &["src/a.rs"]);
    sim.turn(FOREMAN, reply("review-pass", "Clean"));
    sim.suite(CARD, 0);
    sim.settle_actions();
    for a in sim.pending().into_iter().filter(|a| matches!(a.what, ActionWhat::Comment { .. })) {
        sim.returned(&a.id, Ok(json!({})));
    }
    assert_eq!(sim.stage(CARD), Stage::Done);
    let kept = sim.state.agents[FOREMAN].clone();
    assert!(kept.session.is_some() && kept.choice.is_some());
    let requests = sim.engine_to(CARD, "orchestrator:ex").len();

    sim.apply(Event::OpenPrsRead { project: "ex".into(), prs: vec![open_pr(5603, &second)] });
    assert_eq!(sim.card(CARD).run, 2);
    let waiting = &sim.state.agents[FOREMAN];
    assert_eq!(waiting.difficulty.as_ref().unwrap().to_string(), "3.0");
    assert_eq!(waiting.session, kept.session);
    assert_eq!(waiting.choice, kept.choice);
    assert_eq!(sim.engine_to(CARD, "orchestrator:ex").len(), requests);

    settle_fetch(&mut sim, "ex", "feat-5603", &second, "base1");
    prepare_entry_round(&mut sim, CARD, &sha("c2"), &["src/a.rs"]);
    assert!(sim.state.agents[FOREMAN].owed.is_some());
    assert!(sim.owed(FOREMAN));
    sim.turn_started(FOREMAN);
    assert_eq!(sim.state.agents[FOREMAN].session, kept.session);
}

#[test]
fn reopening_a_closed_pr_review_keeps_a_new_pick_through_closing() {
    const CARD: &str = "pr-ex-5603";
    const FOREMAN: &str = "pr-ex-5603/foreman";
    for closing_running in [false, true] {
        let mut sim = Sim::new();
        let head = sha("h1");
        sim.apply(Event::OpenPrsRead { project: "ex".into(), prs: vec![open_pr(5603, &head)] });
        settle_fetch(&mut sim, "ex", "feat-5603", &head, "base1");
        drive_entry_to_round(&mut sim, CARD, &sha("c1"), &["src/a.rs"]);
        for _ in 0..3 {
            let id = sim.turn_started(FOREMAN);
            let session = SessionSeen { started: true, tools: true, ..SessionSeen::default() };
            let end = JobEnd::Finished { reply: Ok(reply("working", "Step")), session };
            sim.apply(Event::JobEnded { id, end });
            sim.operator(json!({"say": {"place": CARD, "text": "Continue."}})).unwrap();
        }
        sim.suite(CARD, 0);
        sim.operator(json!({"close": {"card": CARD, "why": "Restart."}})).unwrap();
        assert!(sim.state.agents[FOREMAN].retiring.as_ref().is_some_and(|r| r.remove && !r.asked));
        for job in sim.open_jobs(|p| matches!(p, Purpose::Bundle { .. })) {
            sim.end_job(&job, json!({"branch": "feat-5603", "clean": true, "dirty": [], "bundle": false}));
        }
        sim.settle_actions();
        let closing = closing_running.then(|| sim.turn_started(FOREMAN));
        assert_eq!(sim.state.agents[FOREMAN].choice.as_ref().unwrap().effort, Effort::Xhigh);

        sim.operator(json!({"review": {"project": "ex", "pr": 5603, "difficulty": "3.5"}})).unwrap();
        sim.operator(json!({"pick": {"agent": FOREMAN, "effort": "high"}})).unwrap();
        assert_eq!(sim.card(CARD).run, 2);
        if let Some(id) = closing {
            finish_turn(&mut sim, id.clone(), json!({"feedback": "Nothing.", "mork_feedback": "Nothing."}));
            assert_eq!(sim.state.jobs[&id].settled, Some(Settlement::Stopped));
        }
        assert!(sim.state.agents[FOREMAN].retiring.is_none());
        settle_fetch(&mut sim, "ex", "feat-5603", &head, "base1");
        prepare_entry_round(&mut sim, CARD, &sha("c2"), &["src/a.rs"]);
        let notices = sim.actions().into_iter().filter(|a| {
            matches!(&a.what,
            ActionWhat::Comment { pr: 5603, body, .. } if body == "Review started on 6831000.")
        });
        assert_eq!(notices.count(), 2, "both rounds reviewed the same PR head");

        let a = &sim.state.agents[FOREMAN];
        let pick = a.pending.as_ref().or(a.choice.as_ref()).expect("the reopened run keeps its pick");
        assert_eq!((pick.cli, pick.model.as_str(), pick.effort), (Cli::Codex, SOL, Effort::High));
        assert!(sim.owed(FOREMAN), "the new round is due with closing_running={closing_running}");
    }
}

fn fail_entry_round_one(sim: &mut Sim, rc: &str, h1: &Sha, c1: &Sha) {
    sim.apply(Event::OpenPrsRead { project: "ex".into(), prs: vec![open_pr(5603, h1)] });
    settle_fetch(sim, "ex", "feat-5603", h1, "base1");
    drive_entry_to_round(sim, rc, c1, &["src/a.rs"]);
    let base = &sim.journal.iter().find(|(_, k, id, _)| k == "card.base" && id.as_deref() == Some(rc)).unwrap().3;
    assert_eq!(base["base"], json!(sha("base1")));
    assert_eq!(base["at"], json!(h1));
    let ask = &sim.journal.iter().find(|(_, k, _, _)| k == "review.asked").unwrap().3;
    assert_eq!((&ask["lines"], &ask["files"]), (&json!(57), &json!(1)));
    sim.turn_sending(
        &format!("{rc}/foreman"),
        &[json!({"spawn": {"card": rc, "role": "reviewer", "topic": "correctness", "task": "Check", "difficulty": "correctness=3.5"}})],
        reply("working", "Spawned"),
    );
    sim.turn(
        &format!("{rc}/reviewer-1"),
        verdict_reply("review-fail", "Bug", vec![finding("src/a.rs", 10, "bug in a")]),
    );
    sim.turn(
        &format!("{rc}/foreman"),
        verdict_reply("review-fail", "Failed", vec![finding("src/a.rs", 10, "[reviewer-1] bug in a")]),
    );
    sim.suite(rc, 0);
    assert!(sim.has_action(|w| matches!(w,mork_types::action::ActionWhat::Comment { source:Some(s),.. } if &s.head == h1 && &s.candidate == c1)));
    sim.settle_actions();
}

#[test]
fn pr_entry_round_not_superseded_by_own_commit_and_resolve_succeeds() {
    let mut sim = Sim::new();
    let (h1, c1, h2, c2, h3) = (sha("h1"), sha("c1"), sha("h2"), sha("c2"), sha("h3"));
    let rc = "pr-ex-5603";
    fail_entry_round_one(&mut sim, rc, &h1, &c1);

    sim.apply(Event::OpenPrsRead { project: "ex".into(), prs: vec![open_pr(5603, &h2)] });
    settle_fetch(&mut sim, "ex", "feat-5603", &h2, "base1");
    drive_entry_to_round(&mut sim, rc, &c2, &["src/a.rs"]);
    sim.turn_sending(
        &format!("{rc}/foreman"),
        &[json!({"say": {"place": rc, "to": "reviewer-1", "text": "Verify #1", "kind": "request"}})],
        reply("working", "Asked"),
    );
    let r2_job = sim.turn_started(&format!("{rc}/reviewer-1"));

    // Poller reports c2 (round 2's own commit, while card.head is h2): keeps round 2 and syncs head to c2.
    let superseded_before = sim.journal.iter().filter(|(_, k, _, _)| k == "review.superseded").count();
    let moved_before = sim.journal.iter().filter(|(_, k, _, _)| k == "entry.moved").count();
    sim.apply(Event::OpenPrsRead { project: "ex".into(), prs: vec![open_pr(5603, &c2)] });
    assert_eq!(sim.journal.iter().filter(|(_, k, _, _)| k == "review.superseded").count(), superseded_before);
    assert_eq!(sim.journal.iter().filter(|(_, k, _, _)| k == "entry.moved").count(), moved_before);
    let card = sim.card(rc);
    assert_eq!(card.head.as_ref(), Some(&c2));
    assert!(card.landing.is_some());
    assert!(card.review.as_deref().and_then(Review::open).is_some_and(|o| o.n == 2 && o.head.as_ref() == Some(&c2)));

    // Reviewer-1's resolve in round 2 succeeds, and finishing records Finished { head: c2 } with no repeat round.
    let ans =
        sim.cmd(Sender::Agent(AgentKey::new(format!("{rc}/reviewer-1"))), json!({"resolve": {"card": rc, "n": 1}}));
    assert!(ans.is_ok(), "resolve in round 2 must succeed: {ans:?}");
    finish_turn(&mut sim, r2_job, reply("review-pass", "Fixed"));
    sim.turn(&format!("{rc}/foreman"), reply("review-pass", "Clean"));
    sim.suite(rc, 0);
    sim.settle_actions();
    assert_eq!(sim.card(rc).review.unwrap().finished.unwrap().head, c2);

    // Subsequent poll of c2 does not restart the entry, whereas a genuinely new head h3 does.
    sim.apply(Event::OpenPrsRead { project: "ex".into(), prs: vec![open_pr(5603, &c2)] });
    assert_eq!(sim.journal.iter().filter(|(_, k, _, _)| k == "entry.moved").count(), moved_before);
    sim.apply(Event::OpenPrsRead { project: "ex".into(), prs: vec![open_pr(5603, &h3)] });
    assert_eq!(sim.journal.iter().filter(|(_, k, _, _)| k == "entry.moved").count(), moved_before + 1);
}

fn fetched_pr_head(sim: &mut Sim, card: &str, change: &mork_types::review::HeadChange, same: bool, base: &str) {
    let base = sha(base);
    sim.returned(
        &change.fetch,
        Ok(json!({"base_tip": base, "tips": {"master": base}, "review_heads": {card: [change, same]}})),
    );
}

#[test]
fn identical_pr_diff_keeps_the_verdict_and_reports_on_the_latest_head() {
    let mut sim = Sim::new();
    let (h1, h2, h3, candidate) = (sha("h1"), sha("h2"), sha("h3"), sha("candidate"));
    let card = "pr-ex-5603";
    sim.apply(Event::OpenPrsRead { project: "ex".into(), prs: vec![open_pr(5603, &h1)] });
    settle_fetch(&mut sim, "ex", "feat-5603", &h1, "base1");
    drive_entry_to_round(&mut sim, card, &candidate, &["src/a.rs"]);
    let foreman = sim.turn_started("pr-ex-5603/foreman");
    sim.suite(card, 0);

    sim.apply(Event::OpenPrsRead { project: "ex".into(), prs: vec![open_pr(5603, &h2)] });
    let stale = sim.card(card).review.unwrap().head_change.unwrap();
    sim.apply(Event::OpenPrsRead { project: "ex".into(), prs: vec![open_pr(5603, &h3)] });
    let current = sim.card(card).review.unwrap().head_change.unwrap();
    fetched_pr_head(&mut sim, card, &stale, true, "base1");
    assert_eq!(sim.card(card).head, Some(h1));

    finish_turn(&mut sim, foreman, reply("review-pass", "Clean"));
    let review = sim.card(card).review.unwrap();
    assert!(review.finished.is_none() && review.open().is_none(), "the submitted verdict must block publication");
    assert!(matches!(review.pending().unwrap().verdict, Some(Verdict::Deferred(_))));
    assert!(review.approved.is_empty());
    fetched_pr_head(&mut sim, card, &current, true, "base1");
    let review = sim.card(card).review.unwrap();
    assert_eq!(review.rounds.len(), 1);
    assert_eq!(review.rounds[0].commit, candidate);
    assert_eq!(review.rounds[0].head.as_ref(), Some(&h3));
    assert_eq!(review.finished.unwrap().head, h3);
}

#[test]
fn an_unproven_pr_diff_supersedes_the_running_round_after_fetch() {
    let mut sim = Sim::new();
    let (h1, h2) = (sha("h1"), sha("h2"));
    let card = "pr-ex-5603";
    sim.apply(Event::OpenPrsRead { project: "ex".into(), prs: vec![open_pr(5603, &h1)] });
    settle_fetch(&mut sim, "ex", "feat-5603", &h1, "base1");
    drive_entry_to_round(&mut sim, card, &sha("candidate"), &["src/a.rs"]);
    sim.apply(Event::OpenPrsRead { project: "ex".into(), prs: vec![open_pr(5603, &h2)] });
    sim.turn(
        "pr-ex-5603/foreman",
        verdict_reply("review-fail", "Bug", vec![finding("src/a.rs", 1, "bug on the previous head")]),
    );
    let review = sim.card(card).review.unwrap();
    assert!(matches!(review.pending().unwrap().verdict, Some(Verdict::Deferred(_))));
    assert!(review.raised.is_empty());
    fetched_pr_head(&mut sim, card, &review.head_change.unwrap(), false, "base2");

    let c = sim.card(card);
    assert_eq!(c.head, Some(h2));
    assert_eq!(c.base_tip, Some(sha("base2")));
    let review = c.review.unwrap();
    assert_eq!(review.rounds[0].verdict, Some(Verdict::Superseded));
    assert!(review.raised.is_empty() && review.pending().is_none());
}

#[test]
fn deferred_pr_verdict_covers_reviewer_wakes_and_refuses_a_second_verdict() {
    let mut sim = Sim::new();
    let (h1, h2) = (sha("h1"), sha("h2"));
    let card = "pr-ex-5603";
    let foreman = "pr-ex-5603/foreman";
    sim.apply(Event::OpenPrsRead { project: "ex".into(), prs: vec![open_pr(5603, &h1)] });
    settle_fetch(&mut sim, "ex", "feat-5603", &h1, "base1");
    drive_entry_to_round(&mut sim, card, &sha("candidate"), &["src/a.rs"]);
    let spawn = |topic| json!({"spawn": {"card": card, "role": "reviewer", "topic": topic, "task": "Review", "difficulty": "correctness=3.5"}});
    sim.turn_sending(foreman, &[spawn("Correctness"), spawn("Performance")], reply("working", "Tasked"));
    let first = sim.turn_started("pr-ex-5603/reviewer-1");
    let late = sim.turn_started("pr-ex-5603/reviewer-2");
    let wake = json!({"say": {"place": card, "text": "Check the review status"}});
    sim.operator(wake.clone()).unwrap();
    let job = sim.turn_started(foreman);
    sim.state.jobs.get_mut(&job).unwrap().spec.live = None;
    finish_turn(&mut sim, first, reply("review-pass", "Correctness clear"));
    assert_eq!(sim.state.agents[foreman].report_round, Some(1));
    sim.apply(Event::OpenPrsRead { project: "ex".into(), prs: vec![open_pr(5603, &h2)] });
    finish_turn(&mut sim, job, reply("review-pass", "Clean"));
    assert!(!sim.owed(foreman));
    finish_turn(&mut sim, late, reply("review-pass", "Performance clear"));
    assert!(!sim.owed(foreman));

    sim.operator(wake).unwrap();
    let (job, prompt) = sim.turn_started_with_argv(foreman, &["x"]);
    assert!(sim.state.jobs[&job].head.is_none());
    assert!(prompt.contains("Round 1 has a verdict awaiting the PR head comparison."));
    finish_turn(
        &mut sim,
        job,
        verdict_reply("review-fail", "Changed verdict", vec![finding("src/a.rs", 1, "a later finding")]),
    );
    assert!(sim.journal.iter().any(|(_, k, _, _)| k == "review.stale"));
    assert!(sim.engine_to(card, "foreman").iter().any(|m| m.headline == "verdict not counted"));
    let review = sim.card(card).review.unwrap();
    assert!(matches!(&review.pending().unwrap().verdict, Some(Verdict::Deferred(r)) if r.findings.is_empty()));
}

#[test]
fn polling_retries_a_pr_comparison_that_finished_while_stopped() {
    let mut sim = Sim::new();
    let (h1, h2) = (sha("h1"), sha("h2"));
    let card = "pr-ex-5603";
    let poll = |sim: &mut Sim| sim.apply(Event::OpenPrsRead { project: "ex".into(), prs: vec![open_pr(5603, &h2)] });
    sim.apply(Event::OpenPrsRead { project: "ex".into(), prs: vec![open_pr(5603, &h1)] });
    settle_fetch(&mut sim, "ex", "feat-5603", &h1, "base1");
    drive_entry_to_round(&mut sim, card, &sha("candidate"), &["src/a.rs"]);
    poll(&mut sim);
    let first = sim.card(card).review.unwrap().head_change.unwrap();
    sim.operator(json!({"stop": {"card": card}})).unwrap();
    fetched_pr_head(&mut sim, card, &first, true, "base1");
    sim.operator(json!({"resume": {"card": card}})).unwrap();
    poll(&mut sim);
    let next = sim.card(card).review.unwrap().head_change.unwrap();
    assert_ne!(first.fetch, next.fetch);
    poll(&mut sim);
    assert_eq!(sim.card(card).review.unwrap().head_change.as_ref(), Some(&next));
    fetched_pr_head(&mut sim, card, &next, true, "base1");
    assert_eq!(sim.card(card).head, Some(h2));
}

fn setup_linked_round_two(sim: &mut Sim, card: &str, c2: &Sha) -> (String, JobId) {
    sim.through_brief(card, "web");
    sim.built(card, "h1", "base1");
    sim.checks(card, 0, &[]);
    sim.candidate(card);
    sim.round_asked(card);
    let rc = sim.review_card(card);
    sim.turn_sending(
        &format!("{rc}/foreman"),
        &[json!({"spawn": {"card": rc, "role": "reviewer", "topic": "correctness", "task": "Check", "difficulty": "correctness=3.5"}})],
        reply("working", "Spawned"),
    );
    sim.turn(
        &format!("{rc}/reviewer-1"),
        verdict_reply("review-fail", "Bug", vec![finding("src/a.rs", 10, "bug in a")]),
    );
    sim.round_ends(card, &[], &[finding("src/a.rs", 10, "[reviewer-1] bug in a")]);
    sim.proofs_copied();
    sim.suite(card, 0);
    sim.settle_actions();
    sim.imported(card);

    sim.built(card, "h2", "base1");
    sim.checks(card, 0, &[]);
    let cand_id = sim.open_jobs(|p| matches!(p, Purpose::Candidate { card: c, .. } if c.as_str() == card))[0].clone();
    let tree = format!("tree-{c2}");
    let made = Made {
        cargo: false,
        diff_size: None,
        commit: Some(c2.clone()),
        tree: Some(tree.clone()),
        contents: contents("h2", &["src/a.rs"]),
        conflicts: Vec::new(),
        into_pushed: false,
        review_changes: None,
    };
    sim.end_job(&cand_id, serde_json::to_value(made).unwrap());
    train_checks(sim, card, c2, &tree, &[]);
    sim.round_asked(card);
    sim.turn_sending(
        &format!("{rc}/foreman"),
        &[json!({"say": {"place": rc, "to": "reviewer-1", "text": "Verify #1", "kind": "request"}})],
        reply("working", "Asked"),
    );
    let r2_job = sim.turn_started(&format!("{rc}/reviewer-1"));
    (rc, r2_job)
}

#[test]
fn linked_branch_round_not_superseded_by_own_commit_and_resolve_succeeds() {
    let mut sim = Sim::new();
    let card = "web-1";
    let c2 = sha("c2");
    let (rc, r2_job) = setup_linked_round_two(&mut sim, card, &c2);

    // Taking round 2's own candidate commit c2 as head keeps verification and round 2 intact without replacement checks.
    let superseded_before = sim.journal.iter().filter(|(_, k, _, _)| k == "review.superseded").count();
    sim.operator(json!({"say": {"place": card, "to": "builder", "text": "ping", "kind": "request"}})).unwrap();
    sim.built(card, "c2", "base1");
    assert_eq!(sim.journal.iter().filter(|(_, k, _, _)| k == "review.superseded").count(), superseded_before);
    assert_eq!(sim.card(card).stage, Stage::Merging);
    assert!(sim.card(card).landing.is_some());
    assert!(sim.open_jobs(|p| matches!(p, Purpose::Check { card: c, .. } if c.as_str() == card)).is_empty());
    assert!(
        sim.card(&rc)
            .review
            .as_deref()
            .and_then(Review::open)
            .is_some_and(|o| o.n == 2 && o.submitted.as_ref() == Some(&c2))
    );

    let ans =
        sim.cmd(Sender::Agent(AgentKey::new(format!("{rc}/reviewer-1"))), json!({"resolve": {"card": rc, "n": 1}}));
    assert!(ans.is_ok(), "resolve in round 2 must succeed: {ans:?}");
    assert!(sim.card(&rc).review.unwrap().raised[0].resolved);
    finish_turn(&mut sim, r2_job, reply("review-pass", "Fixed"));

    // A genuinely different head h3 still supersedes round 2.
    sim.operator(json!({"say": {"place": card, "to": "builder", "text": "fix", "kind": "request"}})).unwrap();
    sim.built(card, "h3", "base1");
    assert_eq!(sim.journal.iter().filter(|(_, k, _, _)| k == "review.superseded").count(), superseded_before + 1);
    assert_eq!(sim.card(&rc).review.unwrap().rounds[1].verdict, Some(Verdict::Superseded));
}

#[test]
fn adopt_and_branch_repeat_still_supersede() {
    let mut sim = Sim::new();
    let head = sha("h1");
    let rc = "pr-ex-7";
    let foreman = "pr-ex-7/foreman";
    sim.config.seats.entry("review-foreman".into()).or_default().wall = Some(Wall::None);
    sim.scores = common::scores_with(&[
        json!({"seat": "review-foreman", "cli": "claude", "model": OPUS, "effort": "high", "elo": 1000, "price": 1}),
    ]);

    // Start a live PR entry reviewing head h1 (candidate commit also h1).
    sim.apply(Event::OpenPrsRead { project: "ex".into(), prs: vec![open_pr(7, &head)] });
    settle_fetch(&mut sim, "ex", "feat-7", &head, "base1");
    drive_entry_to_round(&mut sim, rc, &head, &["src/a.rs"]);
    sim.operator(json!({"pick": {"agent": foreman, "model": SOL, "effort": "xhigh"}})).unwrap();
    sim.turn(foreman, reply("working", "Reading"));
    let old = sim.state.agents[foreman].choice.as_ref().unwrap();
    assert_eq!((old.cli, old.by.as_str()), (Cli::Codex, "operator"));

    // Our full card ex-1 owns PR 7 and enters verification on the same head h1: adoption must supersede round 1.
    sim.through_brief("ex-1", "ex");
    let mut ours = sim.card("ex-1");
    ours.pr = Some(7);
    sim.state.cards.insert(CardId::new("ex-1"), ours);
    sim.built("ex-1", "h1", "base1");
    sim.checks("ex-1", 0, &[]);
    sim.candidate("ex-1");

    let adopted = sim.card(rc);
    assert_eq!(adopted.stage, Stage::Review);
    assert!(adopted.landing.is_none());
    let review = adopted.review.unwrap();
    assert_eq!(review.of, Some(CardId::new("ex-1")));
    assert_eq!(review.rounds[0].verdict, Some(Verdict::Superseded));
    assert!(review.open().is_some_and(|o| o.n == 2));
    let a = &sim.state.agents[foreman];
    assert!(mork_core::agents::models::launching(&sim.state, &sim.config, a).is_none());
    let clone = sim.open_jobs(|p| matches!(p, Purpose::Clone { card, .. } if card.as_str() == rc))[0].clone();
    sim.end_job(&clone, json!({"at": head}));
    assert!(!sim.owed(foreman));
    sim.price_pool("claude live", 200);
    sim.apply(Event::Tick);
    let a = &sim.state.agents[foreman];
    assert_eq!(a.difficulty.as_ref().unwrap().to_string(), "3.5");
    let pending = a.pending.as_ref().unwrap();
    assert_eq!((pending.cli, pending.by.as_str()), (Cli::Claude, "engine"));
    sim.turn_started(foreman);
    assert!(!sim.state.agents[foreman].session_started);

    // The operator's `review.branch` repeat (head = None) still supersedes an open round.
    sim.operator(json!({"review.branch": {"project": "web", "branch": "colleague-br", "difficulty": "3.5"}})).unwrap();
    settle_fetch(&mut sim, "web", "colleague-br", &head, "base1");
    let brc = "branch-web-colleague-br";
    drive_entry_to_round(&mut sim, brc, &head, &["src/a.rs"]);
    sim.operator(json!({"review.branch": {"project": "web", "branch": "colleague-br", "difficulty": "3.5"}})).unwrap();
    assert_eq!(sim.card(brc).review.unwrap().rounds[0].verdict, Some(Verdict::Superseded));
}

#[test]
fn sync_open_head_skips_while_prepare_runs() {
    let mut sim = Sim::new();
    let (h1, c1, h2, c2) = (sha("h1"), sha("c1"), sha("h2"), sha("c2"));
    let rc = "pr-ex-5603";
    fail_entry_round_one(&mut sim, rc, &h1, &c1);

    sim.apply(Event::OpenPrsRead { project: "ex".into(), prs: vec![open_pr(5603, &h2)] });
    settle_fetch(&mut sim, "ex", "feat-5603", &h2, "base1");
    drive_entry_to_round(&mut sim, rc, &c2, &["src/a.rs"]);

    // Stop and resume so a new Candidate job for h2 is running in Landing::Prepare while round 2 stays open on c2.
    sim.suite(rc, 0);
    sim.operator(json!({"stop": {"card": rc}})).unwrap();
    sim.operator(json!({"resume": {"card": rc}})).unwrap();
    settle_fetch(&mut sim, "ex", "feat-5603", &h2, "base1");
    assert!(matches!(sim.card(rc).landing, Some(Landing::Prepare(_))));

    // Polling c2 while Prepare runs must not rewrite Card.head and stale the in-flight Candidate job.
    sim.apply(Event::OpenPrsRead { project: "ex".into(), prs: vec![open_pr(5603, &c2)] });
    assert_eq!(sim.card(rc).head.as_ref(), Some(&h2));

    let cand_id = sim.open_jobs(|p| matches!(p, Purpose::Candidate { card, .. } if card.as_str() == rc))[0].clone();
    let made = Made {
        cargo: false,
        diff_size: None,
        commit: Some(c2.clone()),
        tree: Some(format!("tree-{c2}-rebuilt")),
        contents: contents(c2.as_str(), &["src/a.rs"]),
        conflicts: Vec::new(),
        into_pushed: false,
        review_changes: Some(contents(c2.as_str(), &["src/a.rs"])),
    };
    sim.end_job(&cand_id, serde_json::to_value(made).unwrap());
    assert!(matches!(sim.card(rc).landing, Some(Landing::Test(_))), "Prepare job must advance to Test");

    // Once past Prepare, polling c2 syncs Card.head and the open round's source head to c2.
    sim.apply(Event::OpenPrsRead { project: "ex".into(), prs: vec![open_pr(5603, &c2)] });
    assert_eq!(sim.card(rc).head.as_ref(), Some(&c2));
    assert!(sim.card(rc).review.as_deref().and_then(Review::open).is_some_and(|o| o.head.as_ref() == Some(&c2)));
}

#[test]
fn a_secret_stops_a_pr_entry_before_its_round() {
    let mut sim = Sim::new();
    let head = sha("h1");
    let rc = "pr-ex-5603";
    sim.apply(Event::OpenPrsRead { project: "ex".into(), prs: vec![open_pr(5603, &head)] });
    settle_fetch(&mut sim, "ex", "feat-5603", &head, "base1");
    sim.candidate(rc);
    let checks = |p: &Purpose| matches!(p, Purpose::TrainRun { card, checks: true, .. } if card.as_str() == rc);
    let jobs = sim.open_jobs(checks);
    let purpose = sim.purpose(&jobs[0]);
    let hit = "a credential, in fixture:2 (commit h1)";
    sim.answer_job("candidate checks", checks, json!({"secret_hit": hit}));
    assert!(
        sim.state.asks.values().any(|a| {
            a.open
                && a.card.as_deref() == Some(rc)
                && a.kind == mork_types::ask::AskKind::Checks
                && a.text.contains(hit)
        }),
        "the PR's checks notice must identify the detected credential and its location"
    );
    let card = sim.card(rc);
    assert_eq!(card.failed_job.as_ref(), Some(&purpose));
    assert!(card.review.as_ref().unwrap().rounds.is_empty());
    assert!(sim.open_jobs(|p| matches!(p, Purpose::TrainRun { checks: false, .. })).is_empty());
}

fn check_colleague_rounds(full_project: &str) {
    let mut sim = Sim::new();
    let head = sha("feature");
    let summaries = ["@stylistic/semi: missing semicolon", "jscpd/copied-block: clone", "new words finding in title"];
    let findings: Vec<_> = summaries
        .iter()
        .copied()
        .chain(["no-undef: unknown variable"])
        .map(|summary| json!({"tool": "lint", "file": "src/a.js", "line": 1, "summary": summary}))
        .collect();
    let mut config = json!(sim.config);
    config["projects"][full_project]["colleague_review"] = json!("full");
    sim.config = serde_json::from_value(config).unwrap();
    sim.apply(Event::OpenPrsRead { project: "ex".into(), prs: vec![open_pr(7, &head)] });
    sim.operator(json!({"review.branch": {"project": "web", "branch": "feature", "difficulty": "3.5"}})).unwrap();

    for (project, card, branch) in [("ex", "pr-ex-7", "feat-7"), ("web", "branch-web-feature", "feature")] {
        settle_fetch(&mut sim, project, branch, &head, "base1");
        sim.candidate(card);
        train_checks(&mut sim, card, &head, &format!("tree-{head}"), &findings);
        sim.answer_job(
            "review clone",
            |p| matches!(p, Purpose::Clone { card: c, .. } if c.as_str() == card),
            json!({"at": head}),
        );
        let request = sim.engine_to(card, "foreman").into_iter().find(|m| m.headline == "Review round 1").unwrap().text;
        assert!(request.contains("select topics from the current round's changed files"));
        assert!(request.contains("no-undef: unknown variable"));
        for summary in summaries {
            assert_eq!(request.contains(summary), project == full_project, "{card}: {summary}");
        }
        if project == full_project {
            assert!(request.contains("The checks found 4:"));
            assert!(request.contains("Enforce the repository's AGENTS.md, architecture and test style"));
            assert!(request.contains("Product and business decisions belong to the author and stakeholders"));
        } else {
            for label in ["ESLint style", "copies", "words"] {
                assert!(request.contains(&format!("Dropped {label} findings: 1.")));
            }
            assert!(request.contains("count what remains only where it proves a finding"));
            assert!(
                request.contains("Conformance to the repository's AGENTS.md or to our own test style is no finding")
            );
        }
    }
}

#[test]
fn full_colleague_pr_and_default_colleague_branch_receive_their_projects_review_bars() {
    check_colleague_rounds("ex");
}

#[test]
fn full_colleague_branch_and_default_colleague_pr_receive_their_projects_review_bars() {
    check_colleague_rounds("web");
}

#[test]
fn standard_review_explains_an_exit_one_with_only_omitted_lint_findings() {
    let mut sim = Sim::new();
    let (card, head) = ("pr-ex-7", sha("h1"));
    sim.apply(Event::OpenPrsRead { project: "ex".into(), prs: vec![open_pr(7, &head)] });
    settle_fetch(&mut sim, "ex", "feat-7", &head, "base1");
    sim.candidate(card);
    train_checks(
        &mut sim,
        card,
        &head,
        &format!("tree-{head}"),
        &[json!({"tool": "lint", "file": "src/a.js", "line": 1, "summary": "jscpd/copied-block: repeated code"})],
    );
    sim.answer_job("review clone", |p| matches!(p, Purpose::Clone { .. }), json!({"at": head}));
    let output = &sim.engine_to(card, "foreman").into_iter().find(|m| m.headline == "Review round 1").unwrap().text;
    assert!(output.contains("exited 1 on lint findings omitted by the Standard colleague review bar"));
    assert!(output.contains("Dropped copies findings: 1."));
    assert!(!output.contains("repeated code"));
}

#[test]
fn overlapping_base_move_reverifies_with_the_same_reviewer() {
    let mut sim = Sim::new();
    let card = "web-1";
    sim.through_brief(card, "web");
    sim.built(card, "h1", "base1");
    sim.checks(card, 0, &[]);
    sim.candidate(card);
    sim.round_asked(card);
    let review = sim.review_card(card);
    let foreman = format!("{review}/foreman");
    let reviewer = format!("{review}/reviewer-1");
    let spawn = json!({"spawn": {"card":review,"role":"reviewer","topic":"Correctness","task":"Review the change", "difficulty": "correctness=3.5"}});
    sim.turn_sending(&foreman, &[spawn], reply("working", ""));
    let reviewer_job = sim.turn_started(&reviewer);
    finish_turn(&mut sim, reviewer_job, reply("review-pass", "Clean"));
    sim.round_ends(card, &[], &[]);
    sim.suite(card, 0);
    assert!(sim.state.agents[reviewer.as_str()].retiring.is_none());
    assert!(!sim.owed(&reviewer));

    let move_base = |sim: &Sim| {
        sim.action_of(|what| matches!(what, ActionWhat::MoveBase { card: id, .. } if id.as_str() == card)).id
    };
    sim.returned(&move_base(&sim), Ok(json!({"base_moved":true,"base_tip":sha("base2")})));
    let merged = sha("merged");
    let made = Made {
        cargo: false,
        diff_size: None,
        conflicts: Vec::new(),
        into_pushed: false,
        tree: Some("merged-tree".into()),
        commit: Some(merged.clone()),
        contents: contents("merged", &["src/a.rs"]),
        review_changes: None,
    };
    sim.answer_job(
        "candidate on moved base",
        |p| matches!(p, Purpose::Candidate { on, .. } if *on == sha("base2")),
        json!(made),
    );
    train_checks(&mut sim, card, &merged, "merged-tree", &[]);
    assert!(sim.journal.iter().any(|(_, k, id, data)| {
        k == "merge.reverify" && id.as_deref() == Some(card) && data["base_moved"] == true
    }));
    sim.round_asked(card);
    let (job, prompt) = sim.turn_started_with_argv(&foreman, &["x"]);
    assert!(prompt.contains("reviewer-1 (Correctness): last reviewed round 1"));
    assert!(prompt.contains("any skipped rounds' listed files since its own last reviewed round"));
    assert!(prompt.contains("git diff <its last round's base> <this round's base>"));
    let task =
        json!({"say":{"place":review,"to":"reviewer-1","kind":"request","text":"Review src/a.rs after the base move"}});
    sim.cmd(Sender::Agent(foreman.as_str().into()), task).unwrap();
    finish_turn(&mut sim, job, reply("working", ""));
    let (job, prompt) = sim.turn_started_with_argv(&reviewer, &["x"]);
    assert!(prompt.contains("## Your earlier rounds"));
    finish_turn(&mut sim, job, reply("review-pass", "Clean"));
    sim.round_ends(card, &[], &[]);
    sim.suite(card, 0);
    assert!(sim.state.agents[reviewer.as_str()].retiring.is_none());

    sim.returned(&move_base(&sim), Ok(json!({})));
    assert_eq!([sim.stage(card), sim.stage(&review)], [Stage::Done, Stage::Done]);
    assert!(sim.state.agents.get(reviewer.as_str()).is_none_or(|a| a.retiring.is_some()));
}

fn retargeted_pr(pr: u64, head: &Sha, dest: &str) -> OpenPr {
    OpenPr { dest: dest.into(), ..open_pr(pr, head) }
}

#[test]
fn a_live_pr_review_is_verified_again_when_its_pr_moves_to_another_destination() {
    let mut sim = Sim::new();
    let head = sha("h1");
    let rc = "pr-ex-7";
    sim.apply(Event::OpenPrsRead { project: "ex".into(), prs: vec![open_pr(7, &head)] });
    settle_fetch(&mut sim, "ex", "feat-7", &head, "base1");
    drive_entry_to_round(&mut sim, rc, &head, &["src/a.rs"]);
    assert_eq!(sim.card(rc).review.unwrap().dest.as_deref(), Some("master"));

    sim.apply(Event::OpenPrsRead { project: "ex".into(), prs: vec![retargeted_pr(7, &head, "release")] });
    let moved = sim.card(rc);
    let review = moved.review.clone().unwrap();
    assert_eq!(review.dest.as_deref(), Some("release"));
    assert_eq!(review.rounds[0].verdict, Some(Verdict::Superseded));
    assert_eq!((moved.stage, moved.head.as_ref()), (Stage::Starting, Some(&head)));
    assert!(sim.pending().iter().any(|a| matches!(a.what, ActionWhat::Fetch { .. })));

    // The destination it now holds moves nothing again.
    sim.apply(Event::OpenPrsRead { project: "ex".into(), prs: vec![retargeted_pr(7, &head, "release")] });
    assert_eq!(sim.card(rc), moved);
}

#[test]
fn an_ended_pr_review_reopens_on_another_destination_and_not_on_the_same_one() {
    const CARD: &str = "pr-ex-5603";
    let mut sim = Sim::new();
    let head = sha("h1");
    sim.apply(Event::OpenPrsRead { project: "ex".into(), prs: vec![open_pr(5603, &head)] });
    settle_fetch(&mut sim, "ex", "feat-5603", &head, "base1");
    drive_entry_to_round(&mut sim, CARD, &sha("c1"), &["src/a.rs"]);
    sim.turn("pr-ex-5603/foreman", reply("review-pass", "Clean"));
    sim.suite(CARD, 0);
    sim.settle_actions();
    for a in sim.pending().into_iter().filter(|a| matches!(a.what, ActionWhat::Comment { .. })) {
        sim.returned(&a.id, Ok(json!({})));
    }
    assert_eq!(sim.stage(CARD), Stage::Done);

    sim.apply(Event::OpenPrsRead { project: "ex".into(), prs: vec![open_pr(5603, &head)] });
    assert_eq!((sim.card(CARD).run, sim.stage(CARD)), (1, Stage::Done));
    // Asked for by its author, so the rules still review it off the base.
    let asked = OpenPr { review_requested: true, ..retargeted_pr(5603, &head, "release") };
    sim.apply(Event::OpenPrsRead { project: "ex".into(), prs: vec![asked] });
    let reopened = sim.card(CARD);
    assert_eq!((reopened.run, reopened.review.unwrap().dest.as_deref()), (2, Some("release")));
}

fn assert_rate_and_spawn_order_prompt(text: &str, label: &str) {
    for needle in [
        "Use the `review-cards` skill to select topics from the current round's changed files.",
        "Always task correctness, reuse kept reviewers for applicable topics, and task every raiser with open findings.",
        "never re-rating or replacing kept reviewers",
        "rate every needed new reviewer independently by topic before spawning any of them",
        "spawn them one at a time in descending numeric difficulty",
        "waiting only for each spawn command to return and never for a review to finish",
        "ties in either order",
    ] {
        assert!(text.contains(needle), "{label} missing `{needle}`:\n{text}");
    }
}

#[test]
fn round_prompts_require_rating_new_reviewers_before_spawning_hardest_first() {
    // 1. Our branch review, round 1 and round 2.
    let mut sim = Sim::new();
    let card = "web-1";
    sim.through_brief(card, "web");
    sim.built(card, "h1", "base1");
    sim.checks(card, 0, &[]);
    sim.candidate(card);
    sim.round_asked(card);
    let review = sim.review_card(card);
    let r1 = sim.engine_to(&review, "foreman").into_iter().find(|m| m.headline == "Review round 1").unwrap().text;
    assert_rate_and_spawn_order_prompt(&r1, "our branch round 1");

    sim.round_ends(card, &[], &[finding("src/a.rs", 1, "bug")]);
    sim.proofs_copied();
    sim.suite(card, 0);
    sim.settle_actions();
    sim.imported(card);
    sim.built(card, "h2", "base1");
    sim.checks(card, 0, &[]);
    sim.candidate(card);
    sim.round_asked(card);
    let r2 = sim.engine_to(&review, "foreman").into_iter().find(|m| m.headline == "Review round 2").unwrap().text;
    assert_rate_and_spawn_order_prompt(&r2, "our branch round 2");

    // 2. Our own PR review.
    let mut sim = Sim::new();
    sim.through_brief("ex-1", "ex");
    sim.state.cards.get_mut("ex-1").unwrap().pr = Some(5603);
    let h1 = sha("h1");
    sim.apply(Event::OpenPrsRead { project: "ex".into(), prs: vec![open_pr(5603, &h1)] });
    settle_fetch(&mut sim, "ex", "feat-5603", &h1, "base1");
    drive_entry_to_round(&mut sim, "pr-ex-5603", &sha("c1"), &["src/a.rs"]);
    let own_pr =
        sim.engine_to("pr-ex-5603", "foreman").into_iter().find(|m| m.headline == "Review round 1").unwrap().text;
    assert!(own_pr.contains("This is our card's PR 5603"), "{own_pr}");
    assert_rate_and_spawn_order_prompt(&own_pr, "our PR round 1");

    // 3. Colleague PR review, round 1 and round 2.
    let mut sim = Sim::new();
    let pr_card = "pr-ex-7";
    sim.apply(Event::OpenPrsRead { project: "ex".into(), prs: vec![open_pr(7, &h1)] });
    settle_fetch(&mut sim, "ex", "feat-7", &h1, "base1");
    drive_entry_to_round(&mut sim, pr_card, &sha("c1"), &["src/a.rs"]);
    let pr_r1 = sim.engine_to(pr_card, "foreman").into_iter().find(|m| m.headline == "Review round 1").unwrap().text;
    assert_rate_and_spawn_order_prompt(&pr_r1, "colleague PR round 1");

    sim.turn("pr-ex-7/foreman", verdict_reply("review-fail", "Found bug", vec![finding("src/a.rs", 2, "bug")]));
    sim.suite(pr_card, 0);
    sim.settle_actions();
    for a in sim.pending().into_iter().filter(|a| matches!(a.what, ActionWhat::Comment { .. })) {
        sim.returned(&a.id, Ok(json!({"id": 1})));
    }
    let h2 = sha("h2");
    sim.apply(Event::OpenPrsRead { project: "ex".into(), prs: vec![open_pr(7, &h2)] });
    settle_fetch(&mut sim, "ex", "feat-7", &h2, "base1");
    drive_entry_to_round(&mut sim, pr_card, &sha("c2"), &["src/a.rs"]);
    let pr_r2 = sim.engine_to(pr_card, "foreman").into_iter().find(|m| m.headline == "Review round 2").unwrap().text;
    assert_rate_and_spawn_order_prompt(&pr_r2, "colleague PR round 2");

    // 4. Colleague branch review.
    let mut sim = Sim::new();
    let br_card = "branch-web-feature";
    sim.operator(json!({"review.branch": {"project": "web", "branch": "feature", "difficulty": "3.5"}})).unwrap();
    settle_fetch(&mut sim, "web", "feature", &h1, "base1");
    drive_entry_to_round(&mut sim, br_card, &sha("c1"), &["src/a.rs"]);
    let br_r1 = sim.engine_to(br_card, "foreman").into_iter().find(|m| m.headline == "Review round 1").unwrap().text;
    assert_rate_and_spawn_order_prompt(&br_r1, "colleague branch round 1");
}

#[test]
fn reviewer_rating_skills_match_round_prompt_guidance() {
    let review_cards = include_str!("../../../skills/review-cards/SKILL.md");
    let picking_models = include_str!("../../../skills/picking-models/SKILL.md");
    let orchestrator_picking_models = include_str!("../../../orchestrator-skills/picking-models/SKILL.md");

    assert_eq!(picking_models, orchestrator_picking_models, "shipped picking-models skill copies must match");
    for (name, text) in
        [("skills/review-cards/SKILL.md", review_cards), ("skills/picking-models/SKILL.md", picking_models)]
    {
        assert!(!text.contains("at its spawn"), "{name} kept stale at-spawn timing");
        assert!(!text.contains("when the reviewer starts"), "{name} kept stale start timing");
        for needle in [
            "before spawning any of them",
            "one at a time in descending numeric difficulty",
            "waiting only for each command to return and never for a review to finish",
            "our branch and PR reviews and to colleague PR and branch reviews, including new topics in later rounds",
        ] {
            assert!(text.contains(needle), "{name} missing `{needle}`");
        }
    }
    assert!(review_cards.contains("`integrity=3.4` and `correctness=3.5`"));
    assert!(review_cards.contains("without re-rating or replacing kept reviewers"));
    assert!(picking_models.contains("Existing kept reviewers are neither re-rated nor replaced"));
}

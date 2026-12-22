// fac-651: returning reviewers are told their own earlier verdicts and findings, and the review
// foreman's later-round request lists kept reviewers with their topics and last reviewed rounds.

// why: test code: a failed unwrap is the test failing.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::{Sim, reply, sha};
use mork_core::decide::{Event, JobEnd, SessionSeen};
use mork_types::card::Mode;
use mork_types::review::Verdict;
use mork_types::state::{Retiring, Sender};
use mork_types::{ActionId, AgentKey, CardId};
use serde_json::{Value, json};

fn finding(file: &str, line: i64, summary: &str) -> Value {
    json!({"file": file, "line": line, "summary": summary, "proof": "proof"})
}

fn verdict_reply(outcome: &str, headline: &str, findings: Vec<Value>) -> Value {
    let mut r = reply(outcome, headline);
    r["findings"] = json!(findings);
    r
}

fn start_round_one(sim: &mut Sim, card: &str, head: &str) -> String {
    sim.through_brief(card, "web");
    sim.built(card, head, "base1");
    sim.checks(card, 0, &[]);
    sim.candidate(card);
    sim.round_asked(card);
    sim.review_card(card)
}

fn spawn_cmd(rc: &str, topic: &str, task: &str) -> Value {
    json!({"spawn": {"card": rc, "role": "reviewer", "topic": topic, "task": task, "difficulty": "correctness=3.5"}})
}

fn say_cmd(place: &str, to: &str, text: &str) -> Value {
    json!({"say": {"place": place, "to": to, "text": text, "kind": "request"}})
}

fn run_turn(sim: &mut Sim, key: &str, commands: &[Value], reply: Value) -> String {
    let k = AgentKey::new(key);
    let (id, prompt) = sim.turn_started_with_argv(key, &["x"]);
    for c in commands {
        let answer = sim.cmd(Sender::Agent(k.clone()), c.clone());
        assert!(answer.is_ok(), "{key}'s {c} was refused: {answer:?}");
    }
    let session = SessionSeen { started: true, ..SessionSeen::default() };
    sim.apply(Event::JobEnded { id, end: JobEnd::Finished { reply: Ok(reply), session } });
    prompt
}

#[test]
fn reviewer_can_supply_findings_or_confirm_an_empty_failure_before_reporting() {
    for findings in [vec![finding("src/a.rs", 10, "Lost update")], vec![]] {
        let mut sim = Sim::new();
        let rc = start_round_one(&mut sim, "web-1", "h1");
        let foreman = format!("{rc}/foreman");
        let reviewer = format!("{rc}/reviewer-1");
        sim.turn_sending(&foreman, &[spawn_cmd(&rc, "tests", "Review tests")], reply("working", "Review"));
        assert!(sim.journal.iter().any(|(_, k, _, d)| k == "child.spawned" && d["topic"] == "tests"));
        if findings.is_empty() {
            // Correcting a malformed reply cannot itself confirm a failure the reviewer has yet to report.
            sim.turn(&reviewer, Value::Null);
        }
        let mut empty = reply("review-fail", "Check failed");
        empty["hand"]["message"] = json!("src/a.rs:10 loses the update");
        sim.turn(&reviewer, empty);

        let reports = |sim: &Sim| {
            sim.messages(&rc)
                .into_iter()
                .filter(|m| m.from == Sender::Agent(reviewer.as_str().into()))
                .collect::<Vec<_>>()
        };
        assert!(reports(&sim).is_empty());
        assert!(!sim.owed(&foreman));
        assert!(sim.card(&rc).review.unwrap().open().unwrap().reviewers.is_empty());

        let n = findings.len();
        let corrected = verdict_reply("review-fail", "Final verdict", findings);
        let prompt = run_turn(&mut sim, &reviewer, &[], corrected);
        assert_contains_all(&prompt, &["blocking finding in `findings`", "repeat `review-fail` with empty `findings`"]);
        let reports = reports(&sim);
        assert_eq!(reports.len(), 1);
        assert!(reports[0].text.contains("Final verdict"));
        let review = sim.card(&rc).review.unwrap();
        let verdict = &review.open().unwrap().reviewers["reviewer-1"];
        assert!(!verdict.passed);
        assert_eq!(verdict.findings.len(), n);
        assert_eq!(reports[0].text.contains("Lost update"), n == 1);
        assert!(sim.owed(&foreman));
        assert!(!sim.owed(&reviewer));
    }
}

fn resubmit_after_triage(sim: &mut Sim, card: &str, head: &str, decline: &[&str]) {
    sim.proofs_copied();
    sim.suite(card, 0);
    sim.settle_actions();
    sim.imported(card);
    // An ordinary failed round reaches the builder directly, which declines what it won't fix.
    let rc = sim.review_card(card);
    for n in decline {
        let n: u32 = n.parse().unwrap();
        let declined = json!({"resolve": {"card": rc, "n": n, "declined": true}});
        sim.cmd(Sender::Agent(format!("{card}/builder").into()), declined).unwrap();
    }
    sim.built(card, head, "base1");
    sim.checks(card, 0, &[]);
    sim.candidate(card);
    sim.round_asked(card);
}

fn run_round_one_with_three_reviewers(sim: &mut Sim, card: &str) -> String {
    let rc = start_round_one(sim, card, "h1");
    let foreman = format!("{rc}/foreman");
    sim.turn_sending(
        &foreman,
        &[
            spawn_cmd(&rc, "correctness and tests", "Check correctness"),
            spawn_cmd(&rc, "tests", "Check tests"),
            spawn_cmd(&rc, "design and simplicity", "Check design"),
        ],
        reply("working", "Spawned reviewers"),
    );
    let p1 = run_turn(
        sim,
        &format!("{rc}/reviewer-1"),
        &[],
        verdict_reply("review-fail", "Shared bug", vec![finding("src/a.rs", 10, "shared bug in a")]),
    );
    assert!(!p1.contains("## Your earlier rounds"), "first-pass reviewer saw earlier rounds: {p1}");

    // reviewer-2 replies twice in round 1: its latest verdict in that round must win.
    let r2 = format!("{rc}/reviewer-2");
    run_turn(sim, &r2, &[], verdict_reply("review-fail", "First", vec![finding("src/b.rs", 20, "stale line")]));
    run_turn(
        sim,
        &format!("{rc}/reviewer-3"),
        &[],
        verdict_reply(
            "review-fail",
            "Two findings",
            vec![
                finding("src/a.rs", 10, "duplicate of shared bug"),
                finding("src/c.rs", 5, "style nit dropped by foreman"),
            ],
        ),
    );
    sim.turn_sending(&foreman, &[say_cmd(&rc, "reviewer-2", "Recheck")], reply("working", "Asked again"));
    run_turn(
        sim,
        &r2,
        &[],
        verdict_reply(
            "review-fail",
            "Updated lines",
            vec![finding("src/b.rs", 22, "missing null check"), finding("src/b.rs", 44, "unused helper")],
        ),
    );
    sim.round_ends(
        card,
        &[],
        &[
            finding("src/a.rs", 10, "[reviewer-1] Shared bug in a"),
            finding("src/b.rs", 22, "[reviewer-2] Reworded null check issue"),
        ],
    );
    resubmit_after_triage(sim, card, "h2", &["1"]);
    rc
}

fn assert_contains_all(haystack: &str, needles: &[&str]) {
    for needle in needles {
        assert!(haystack.contains(needle), "missing `{needle}` in:\n{haystack}");
    }
}

fn assert_round_two_prompts(sim: &mut Sim, rc: &str) {
    let p1 = run_turn(sim, &format!("{rc}/reviewer-1"), &[], verdict_reply("review-pass", "Clean", vec![]));
    assert_contains_all(
        &p1,
        &[
            "Review round 2 with the full name in --to",
            "## Your earlier rounds",
            "Round 1 (commit `",
            "failed, 1 finding(s) reported",
            "1. src/a.rs:10: shared bug in a",
            "- #1 (declined) src/a.rs:10: Shared bug in a",
        ],
    );

    let r2 = format!("{rc}/reviewer-2");
    let p2 = run_turn(
        sim,
        &r2,
        &[],
        verdict_reply("review-fail", "Still broken", vec![finding("src/b.rs", 22, "#2 still broken")]),
    );
    assert_contains_all(
        &p2,
        &[
            "failed, 2 finding(s) reported",
            "1. src/b.rs:22: missing null check",
            "2. src/b.rs:44: unused helper",
            "- #2 (open) src/b.rs:22: Reworded null check issue",
        ],
    );
    assert!(!p2.contains("stale line") && !p2.contains("#1"), "unexpected text in r2 prompt: {p2}");

    let p3 = run_turn(sim, &format!("{rc}/reviewer-3"), &[], verdict_reply("review-pass", "Clean", vec![]));
    assert_contains_all(
        &p3,
        &[
            "Review round 2 with the full name in the mention",
            "failed, 2 finding(s) reported",
            "1. src/a.rs:10: duplicate of shared bug",
            "2. src/c.rs:5: style nit dropped by foreman",
            "Kept under your name in round 1's verdict: none.",
        ],
    );
    assert!(!p3.contains("reviewer-1") && !p3.contains("#1"), "blindness violated: {p3}");
}

#[test]
fn returning_reviewer_sees_verdict_reported_and_kept_findings_and_foreman_sees_kept_reviewers() {
    let mut sim = Sim::new();
    let rc = run_round_one_with_three_reviewers(&mut sim, "web-1");
    let foreman = format!("{rc}/foreman");
    let (h1, h2, b1) = (sha("h1"), sha("h2"), sha("base1"));
    let round2_req = sim.engine_to(&rc, "foreman").pop().unwrap().text;
    let r1_line = format!(
        "reviewer-1 (correctness and tests): last reviewed round 1 (commit `{}`, base `{}`): failed, 1 finding(s) reported",
        h1.short(),
        b1.short()
    );
    let r2_line = format!(
        "reviewer-2 (tests): last reviewed round 1 (commit `{}`, base `{}`): failed, 2 finding(s) reported",
        h1.short(),
        b1.short()
    );
    let r3_line = format!(
        "reviewer-3 (design and simplicity): last reviewed round 1 (commit `{}`, base `{}`): failed, 2 finding(s) reported",
        h1.short(),
        b1.short()
    );
    assert_contains_all(&round2_req, &["Kept reviewers from earlier rounds", &r1_line, &r2_line, &r3_line]);

    task_returning_reviewers(&mut sim, &rc, &foreman);
    assert_round_two_prompts(&mut sim, &rc);

    // Re-raising #2 in round 2 shows passed verdicts in round 3's foreman request and survives `fresh`.
    let r2 = format!("{rc}/reviewer-2");
    sim.round_ends("web-1", &[], &[finding("src/b.rs", 22, "[reviewer-2] #2 Still broken in round 2")]);
    resubmit_after_triage(&mut sim, "web-1", "h3", &[]);
    let round3_req = sim.engine_to(&rc, "foreman").pop().unwrap().text;
    let r1_passed = format!(
        "reviewer-1 (correctness and tests): last reviewed round 2 (commit `{}`, base `{}`): passed",
        h2.short(),
        b1.short()
    );
    assert!(round3_req.contains(&r1_passed), "missing passed verdict line `{r1_passed}` in:\n{round3_req}");

    sim.operator(json!({"fresh": {"agent": r2}})).unwrap();
    sim.turn_sending(&foreman, &[say_cmd(&rc, "reviewer-2", "Verify #2 again")], reply("working", "Tasked"));
    let p2_r3 = run_turn(
        &mut sim,
        &r2,
        &[json!({"resolve": {"card": rc, "n": 2}})],
        verdict_reply("review-pass", "Fixed", vec![]),
    );
    assert!(p2_r3.contains("- #2 (from round 1, open) src/b.rs:22: Still broken in round 2"), "{p2_r3}");
}

fn task_returning_reviewers(sim: &mut Sim, rc: &str, foreman: &str) {
    let r1 = format!("{rc}/reviewer-1");
    let r1_dm = format!("{r1}/dm");
    let r2 = format!("{rc}/reviewer-2");
    let r3 = format!("{rc}/reviewer-3");
    let refused = sim.cmd(Sender::Agent(AgentKey::new(foreman)), say_cmd(&r1_dm, &r2, "Wrong reviewer")).unwrap_err();
    assert_eq!(refused.message, format!("a DM holds only its agent, not `{r2}`"));

    sim.turn_sending(
        foreman,
        &[
            say_cmd(&r1_dm, &r1, "Review round 2 with the full name in --to"),
            say_cmd(rc, "reviewer-2", "Verify #2 and check round 2"),
            json!({"say": {
                "place": format!("{r3}/dm"),
                "text": format!("@{r3} Review round 2 with the full name in the mention"),
                "kind": "request",
            }}),
        ],
        reply("working", "Tasked returning reviewers"),
    );
}

fn resumes(sim: &Sim, key: &str) -> bool {
    mork_core::agents::turns::plan(&sim.state, &AgentKey::new(key), sim.ctx(), false).unwrap().resume
}

// The time `key`'s prompt cache goes cold, from its last turn's end.
fn cold_at(sim: &Sim, key: &str) -> i64 {
    mork_core::agents::cache::cold_at(&sim.config, &sim.state.agents[key]).unwrap()
}

#[test]
fn review_seats_start_fresh_at_a_later_round_only_when_their_session_is_stale() {
    let mut sim = Sim::new();
    let rc = run_round_one_with_three_reviewers(&mut sim, "web-1");
    let (foreman, r1) = (format!("{rc}/foreman"), format!("{rc}/reviewer-1"));
    let now = sim.now;
    assert!(resumes(&sim, &foreman), "a warm foreman keeps its session for round 2");
    sim.now = cold_at(&sim, &foreman);
    assert!(!resumes(&sim, &foreman), "a cold foreman starts fresh");
    sim.now = now;
    sim.state.agents.get_mut(foreman.as_str()).unwrap().ran.compacted = true;
    assert!(!resumes(&sim, &foreman), "a compacted foreman starts fresh");
    sim.state.agents.get_mut(foreman.as_str()).unwrap().ran.compacted = false;
    sim.turn_sending(&foreman, &[say_cmd(&rc, "reviewer-1", "Check round 2")], reply("working", "Tasked"));

    assert!(resumes(&sim, &r1), "a warm returning reviewer keeps its session");
    sim.now = cold_at(&sim, &r1);
    let (_, prompt) = sim.turn_started_with_argv(&r1, &["x"]);
    assert!(sim.state.jobs.values().any(|j| j.owner.as_str() == r1 && j.settled.is_none() && j.opening));
    assert_contains_all(
        &prompt,
        &[
            "This session is fresh",
            "## Under review",
            "## Your first task",
            "Check correctness",
            "## Your earlier rounds",
            "1. src/a.rs:10: shared bug in a",
            "Check round 2",
        ],
    );
}

#[test]
fn a_reviewer_past_its_first_turn_of_a_round_keeps_even_a_cold_session() {
    let mut sim = Sim::new();
    let rc = run_round_one_with_three_reviewers(&mut sim, "web-1");
    let (foreman, r1) = (format!("{rc}/foreman"), format!("{rc}/reviewer-1"));
    sim.turn_sending(&foreman, &[say_cmd(&rc, "reviewer-1", "Check round 2")], reply("working", "Tasked"));
    let first = run_turn(&mut sim, &r1, &[], verdict_reply("review-pass", "Clean", vec![]));
    assert!(!first.contains("## Your first task"), "a resumed session already holds its first task");
    sim.turn_sending(&foreman, &[say_cmd(&rc, "reviewer-1", "One more look")], reply("working", "Asked again"));
    sim.now = cold_at(&sim, &r1);
    assert!(resumes(&sim, &r1), "only a round's first turn is a boundary");
}

fn setup_withdrawn_round(sim: &mut Sim, card: &str) -> String {
    let rc = start_round_one(sim, card, "h1");
    let foreman = format!("{rc}/foreman");
    let r1 = format!("{rc}/reviewer-1");
    sim.turn_sending(&foreman, &[spawn_cmd(&rc, "correctness and tests", "Check")], reply("working", "Spawned"));
    run_turn(
        sim,
        &r1,
        &[],
        verdict_reply(
            "review-fail",
            "Four issues",
            vec![
                finding("src/a.rs", 1, "first"),
                finding("src/a.rs", 2, "second"),
                finding("src/a.rs", 3, "third"),
                finding("src/a.rs", 4, "fourth"),
            ],
        ),
    );
    sim.round_ends(
        card,
        &[],
        &[
            finding("src/a.rs", 1, "[reviewer-1] First"),
            finding("src/a.rs", 2, "[reviewer-1] Second"),
            finding("src/a.rs", 3, "[reviewer-1] Third"),
            finding("src/a.rs", 4, "[reviewer-1] Fourth"),
        ],
    );
    sim.suite(card, 0);
    sim.operator(json!({"brief": {"card": card, "words": "Replan"}})).unwrap();
    sim.settle_actions();
    rc
}

fn seed_all_statuses_and_superseded(sim: &mut Sim, rc: &str) {
    let mut card = sim.card(rc);
    assert_eq!(card.mode, Mode::Review);
    let rev = card.review.as_deref_mut().unwrap();
    rev.rounds[0].head = Some(sha("pr-head-1"));
    rev.raised[0].withdrawn = false;
    rev.raised[1].withdrawn = false;
    rev.raised[1].dropped = Some(ActionId::new("act-drop"));
    rev.raised[2].withdrawn = false;
    rev.raised[2].resolved = false;
    rev.raised[2].answer = Some(ActionId::new("act-ans"));
    let mut r2 = rev.rounds[0].clone();
    r2.n = 2;
    r2.asked = None;
    r2.commit = sha("h-sup");
    r2.head = Some(sha("pr-head-2"));
    r2.verdict = Some(Verdict::Superseded);
    r2.named.clear();
    rev.rounds.push(r2);
    sim.state.cards.insert(CardId::new(rc), card);
}

fn replan_and_ask_next_round(sim: &mut Sim, card: &str, head: &str) {
    let mut recap = reply("brief-ready", "New plan");
    recap["hand"]["message"] = json!("- where: src\n---\nNew plan.");
    sim.recap(card, recap);
    sim.settle_actions();
    sim.cmd(
        Sender::Agent(format!("{card}/builder").into()),
        json!({"plan":{"card":card,"deliverable":1,"tasks":"Builder progress only"}}),
    )
    .unwrap();
    sim.built(card, head, "base1");
    sim.checks(card, 0, &[]);
    sim.candidate(card);
    sim.round_asked(card);
}

#[test]
fn finding_statuses_withdrawn_dropped_answered_superseded_afresh_and_resumed_closing_reviewer() {
    let mut sim = Sim::new();
    let rc = setup_withdrawn_round(&mut sim, "web-2");
    let r1 = format!("{rc}/reviewer-1");

    let card = sim.card(&rc);
    let rev = card.review.as_ref().unwrap();
    assert!(rev.raised.iter().all(|f| f.resolved && f.withdrawn));
    assert_eq!(rev.afresh, Some(2));
    assert!(sim.state.agents[r1.as_str()].retiring.is_none());

    seed_all_statuses_and_superseded(&mut sim, &rc);

    let dm = format!("{r1}/dm");
    sim.operator(json!({"say": {"place": dm, "to": "reviewer-1", "text": "Status check", "kind": "request"}})).unwrap();
    let (job_id, prompt) = sim.turn_started_with_argv(&r1, &["x"]);
    assert_contains_all(
        &prompt,
        &[
            "head `",
            "under an earlier plan",
            "- #1 (resolved) src/a.rs:1: First",
            "- #2 (dropped) src/a.rs:2: Second",
            "- #3 (open — answered) src/a.rs:3: Third",
            "- #4 (withdrawn) src/a.rs:4: Fourth",
            "Round 2",
            "superseded — no foreman verdict",
        ],
    );
    assert!(!prompt.contains("Kept under your name in round 2's verdict"), "{prompt}");

    // A reviewer in a resumable closing turn (!remove && !live) stays in kept_reviewers,
    // and its latest reviewed round is round 2 (superseded) with PR head rather than older round 1.
    sim.apply(Event::JobEnded {
        id: job_id,
        end: JobEnd::Finished { reply: Ok(reply("review-pass", "Done")), session: SessionSeen::default() },
    });
    let mut a = sim.state.agents.get(&AgentKey::new(&r1)).unwrap().clone();
    a.retiring = Some(Retiring { remove: false, asked: true, resumed: false });
    sim.state.agents.insert(a.key.clone(), a);

    replan_and_ask_next_round(&mut sim, "web-2", "h2");
    let next_req = sim.engine_to(&rc, "foreman").pop().unwrap().text;
    let foreman = format!("{rc}/foreman");
    let prompt = mork_core::agents::turns::plan(&sim.state, &foreman.into(), sim.ctx(), false).unwrap().prompt;
    assert_replacement_spec(&prompt);
    let expected = format!(
        "reviewer-1 (correctness and tests): last reviewed round 2 (commit `{}`, base `{}`, head `{}`, superseded): failed, 4 finding(s) reported",
        sha("h-sup").short(),
        sha("base1").short(),
        sha("pr-head-2").short()
    );
    assert!(next_req.contains(&expected), "expected `{expected}` in:\n{next_req}");
}

fn assert_replacement_spec(prompt: &str) {
    assert_eq!(prompt.matches("New plan.").count(), 1);
    assert!(prompt.contains("Implementation | Implement the change"));
    assert!(!prompt.contains("Builder progress only"));
}

#[test]
fn reviewer_reads_the_replacement_plan_when_it_returns_after_skipping_a_round() {
    let mut s = Sim::new();
    let card = "web-2";
    let rc = setup_withdrawn_round(&mut s, card);
    replan_and_ask_next_round(&mut s, card, "h2");
    let foreman = format!("{rc}/foreman");
    s.operator(json!({"fresh":{"agent":foreman}})).unwrap();
    assert_replacement_spec(
        &mork_core::agents::turns::plan(&s.state, &foreman.clone().into(), s.ctx(), false).unwrap().prompt,
    );
    s.round_ends(card, &[], &[finding("src/a.rs", 5, "round two")]);
    resubmit_after_triage(&mut s, card, "h3", &[]);
    s.turn_sending(&foreman, &[say_cmd(&rc, "reviewer-1", "Check the latest change")], reply("working", "Tasked"));
    let (job, prompt) = s.turn_started_with_argv(&format!("{rc}/reviewer-1"), &["codex"]);
    assert!(!s.state.jobs[&job].opening);
    assert_replacement_spec(&prompt);
}

#[test]
fn released_reviewer_marked_for_removal_is_omitted_from_kept_reviewers() {
    let mut sim = Sim::new();
    let rc = setup_withdrawn_round(&mut sim, "web-3");
    let key = AgentKey::new(format!("{rc}/reviewer-1"));
    let removed = sim.state.agents.get_mut(&key).unwrap();
    removed.retiring = Some(Retiring { remove: true, asked: false, resumed: false });

    replan_and_ask_next_round(&mut sim, "web-3", "h2");
    let next_req = sim.engine_to(&rc, "foreman").pop().unwrap().text;
    assert!(!next_req.contains("Kept reviewers from earlier rounds"), "{next_req}");
}

#[test]
fn compacted_reviewer_correction_restores_the_subject_and_carried_decisions() {
    let mut sim = Sim::new();
    let card = "web-1";
    let rc = start_round_one(&mut sim, card, "h1");
    let key = format!("{rc}/reviewer-1");
    sim.turn_sending(&format!("{rc}/foreman"), &[spawn_cmd(&rc, "tests", "Review tests")], reply("working", "Review"));
    let (id, _) = sim.turn_started_with_argv(&key, &["claude"]);
    sim.apply(Event::JobEnded {
        id,
        end: JobEnd::Finished {
            reply: Ok(Value::Null),
            session: SessionSeen { started: true, compacted: true, ..SessionSeen::default() },
        },
    });
    sim.state.board.get_mut(card).unwrap().description =
        "operator 01.01: Subject discussion.\noperator 01.01: Decision: Subject rule.\n\nSubject words.".into();
    sim.state.cards.get_mut(card).unwrap().carries.push(mork_types::card::Carried {
        id: "web-2".into(),
        title: "Carried title".into(),
        description: "operator 01.01: Carried discussion.\noperator 01.01: Decision: Carried rule.\n\nCarried words."
            .into(),
        ..Default::default()
    });
    let (job, prompt) = sim.turn_started_with_argv(&key, &["claude"]);
    let recorded = &sim.state.jobs[&job];
    let prefix = &prompt[..recorded.specification_bytes];
    for words in ["## Under review", "Subject words.", "Subject rule.", "Carried words.", "Carried rule."] {
        assert!(prefix.contains(words), "{prefix}");
    }
    assert!(!prefix.contains("discussion."));
    assert!(recorded.request_text().starts_with("Your reply was refused"));
}

#[test]
fn turn_cost_keeps_measured_tool_counts_only() {
    for measured in [true, false] {
        let mut s = Sim::new();
        s.through_brief("web-1", "web");
        let id = s.turn_started("web-1/builder");
        let tools = json!({"calls":3,"failed":1,"by":{"Bash":1}});
        let session = SessionSeen {
            tool_counts: measured.then(|| serde_json::from_value(tools.clone()).unwrap()),
            ..SessionSeen::default()
        };
        s.apply(Event::JobEnded { id, end: JobEnd::Cut { session } });
        let cost = &s.journal.iter().rev().find(|(_, k, _, _)| k == "cost").unwrap().3;
        assert_eq!(cost.get("tools"), measured.then_some(&tools));
    }
}

fn setup_drop_round_two(sim: &mut Sim, card: &str) -> String {
    use mork_types::protocol::ErrorCode;

    let rc = start_round_one(sim, card, "h1");
    let (foreman, r1, r2) = (format!("{rc}/foreman"), format!("{rc}/reviewer-1"), format!("{rc}/reviewer-2"));
    sim.turn_sending(
        &foreman,
        &[spawn_cmd(&rc, "correctness", "Check"), spawn_cmd(&rc, "design", "Check")],
        reply("working", "Spawned"),
    );
    run_turn(sim, &r1, &[], verdict_reply("review-fail", "Issue", vec![finding("src/a.rs", 4, "Mistaken")]));
    run_turn(sim, &r2, &[], verdict_reply("review-fail", "Issue", vec![finding("src/b.rs", 8, "Real bug")]));
    sim.round_ends(
        card,
        &[],
        &[
            finding("src/a.rs", 4, "[reviewer-1] Mistaken read"),
            finding("src/b.rs", 8, "[reviewer-2] Real bug"),
            finding("src/c.rs", 2, "Foreman mistaken read"),
        ],
    );
    sim.proofs_copied();
    sim.suite(card, 0);
    sim.imported(card);

    assert!(
        sim.cmd(Sender::Agent(AgentKey::new(&r1)), json!({"resolve": {"card": rc, "n": 1, "dropped": "wrong"}}))
            .is_err()
    );
    let buzzed = sim
        .cmd(Sender::Agent(AgentKey::new("web-1/builder")), json!({"resolve": {"card": rc, "n": 1, "dropped": "no"}}))
        .unwrap_err();
    assert_eq!(buzzed.code, ErrorCode::Buzz);

    sim.built(card, "h2", "base1");
    sim.checks(card, 0, &[]);
    // Start a turn on reviewer-1 before round 2's clone is owed, then open round 2 so it is stale during an open round.
    sim.operator(say_cmd(&format!("{rc}/reviewer-1/dm"), "reviewer-1", "Note")).unwrap();
    let stale_job = sim.turn_started(&r1);
    sim.candidate(card);
    sim.round_asked(card);
    assert_stale_open_round_drop_refused(sim, &rc, &r1, &stale_job);

    let r2_req = sim.engine_to(&rc, "foreman").pop().unwrap().text;
    assert!(r2_req.contains("--dropped '<words>'"), "{r2_req}");
    sim.turn_sending(
        &foreman,
        &[say_cmd(&rc, "reviewer-1", "Verify #1"), say_cmd(&rc, "reviewer-2", "Verify #2")],
        reply("working", "Tasked"),
    );
    rc
}

fn assert_stale_open_round_drop_refused(sim: &mut Sim, rc: &str, r1: &str, stale_job: &mork_types::JobId) {
    let open_commit = sim.card(rc).review.unwrap().open().unwrap().commit.clone();
    let drop = json!({"resolve": {"card": rc, "n": 1, "dropped": "stale"}});
    let err = sim.cmd(Sender::Agent(AgentKey::new(r1)), drop.clone()).unwrap_err();
    assert!(err.message.contains("isn't from a turn of round 2"), "{err:?}");

    // Matching commit alone still fails when the turn started before round 2 was asked (`seen <= asked`).
    sim.state.jobs.get_mut(stale_job).unwrap().head = Some(open_commit);
    let err = sim.cmd(Sender::Agent(AgentKey::new(r1)), drop).unwrap_err();
    assert!(err.message.contains("isn't from a turn of round 2"), "{err:?}");

    sim.apply(Event::JobEnded {
        id: stale_job.clone(),
        end: JobEnd::Finished {
            reply: Ok(verdict_reply("review-pass", "Noted", vec![])),
            session: SessionSeen::default(),
        },
    });
}

fn assert_drop_guards_and_pass_round_two(sim: &mut Sim, rc: &str) {
    use mork_types::protocol::ErrorCode;

    let (foreman, r1, r2) = (format!("{rc}/foreman"), format!("{rc}/reviewer-1"), format!("{rc}/reviewer-2"));
    let (r1_job, _) = sim.turn_started_with_argv(&r1, &["x"]);
    let open_commit = sim.state.jobs[&r1_job].head.clone();
    sim.state.jobs.get_mut(&r1_job).unwrap().head = Some(sha("h1"));
    let stale_head =
        sim.cmd(Sender::Agent(AgentKey::new(&r1)), json!({"resolve": {"card": rc, "n": 1, "dropped": "old head"}}));
    assert!(stale_head.unwrap_err().message.contains("isn't from a turn of round 2"));
    sim.state.jobs.get_mut(&r1_job).unwrap().head = open_commit;

    assert_eq!(
        sim.cmd(Sender::Agent(AgentKey::new(&r2)), json!({"resolve": {"card": rc, "n": 1, "dropped": "mine"}}))
            .unwrap_err()
            .code,
        ErrorCode::Buzz
    );
    assert!(
        sim.cmd(Sender::Agent(AgentKey::new(&r1)), json!({"resolve": {"card": rc, "n": 1, "dropped": "   "}})).is_err()
    );
    assert!(
        sim.cmd(Sender::Agent(AgentKey::new(&r1)), json!({"answer": {"card": rc, "n": 1, "text": "rebuttal"}}))
            .is_err()
    );
    let dropped_ans = sim
        .cmd(
            Sender::Agent(AgentKey::new(&r1)),
            json!({"resolve": {"card": rc, "n": 1, "dropped": "Mork's reviewer-1 misread the caller invariant."}}),
        )
        .unwrap();
    assert_eq!(dropped_ans["resolve"], json!({"card": rc, "n": 1, "dropped": true}));
    assert!(
        sim.cmd(Sender::Agent(AgentKey::new(&r1)), json!({"resolve": {"card": rc, "n": 1, "dropped": "again"}}))
            .is_err()
    );
    sim.apply(Event::JobEnded {
        id: r1_job,
        end: JobEnd::Finished {
            reply: Ok(verdict_reply("review-pass", "Withdrawn", vec![])),
            session: SessionSeen { started: true, ..SessionSeen::default() },
        },
    });
    run_turn(sim, &r2, &[json!({"resolve": {"card": rc, "n": 2}})], verdict_reply("review-pass", "Verified", vec![]));
    let f_id = sim.turn_started(&foreman);
    sim.cmd(
        Sender::Agent(AgentKey::new(&foreman)),
        json!({"resolve": {"card": rc, "n": 3, "dropped": "Checked wrong file."}}),
    )
    .unwrap();
    sim.apply(Event::JobEnded {
        id: f_id,
        end: JobEnd::Finished { reply: Ok(verdict_reply("review-pass", "Clean", vec![])), session: Default::default() },
    });
}

#[test]
fn internal_branch_reviewer_can_drop_mistaken_finding_without_pr_thread() {
    let mut sim = Sim::new();
    sim.config.internals.hide = true;
    let card = "web-1";
    let rc = setup_drop_round_two(&mut sim, card);
    assert_drop_guards_and_pass_round_two(&mut sim, &rc);

    assert_eq!(sim.card(&rc).review.unwrap().rounds.last().unwrap().verdict, Some(Verdict::Passed));
    let listed = sim.operator(json!({"findings": {"card": rc}})).unwrap();
    let states: Vec<&str> =
        listed["findings"]["findings"].as_array().unwrap().iter().map(|x| x["state"].as_str().unwrap()).collect();
    assert_eq!(states, vec!["dropped", "resolved", "dropped"]);
    assert!(sim.journal.iter().any(|(_, k, _, d)| {
        k == "review.resolved" && d["n"] == 1 && d["dropped"] == true && d["words"].as_str().is_some()
    }));

    let mut cards = std::collections::BTreeMap::new();
    let rows = sim
        .journal
        .iter()
        .filter(|(_, _, c, _)| c.as_deref() == Some(rc.as_str()))
        .map(|(seq, kind, _, data)| mork_core::views::quality::Event {
            seq: *seq,
            time: 100,
            kind: kind.clone(),
            data: data.clone(),
        })
        .collect();
    cards.insert(
        rc.clone(),
        mork_core::views::quality::History { project: "web".into(), mode: "review".into(), rows, legacy: None },
    );
    let q = mork_core::views::quality::aggregate(0, &cards);
    let fixed_total: usize = q.findings.iter().map(|r| r.counts.fixed).sum();
    let declined_total: usize = q.findings.iter().map(|r| r.counts.declined).sum();
    assert_eq!((fixed_total, declined_total), (1, 0));

    sim.suite(card, 1);
    sim.imported(card);
    sim.built(card, "h3", "base1");
    sim.checks(card, 0, &[]);
    sim.candidate(card);
    sim.round_asked(card);
    let r3_req = sim.engine_to(&rc, "foreman").pop().unwrap().text;
    assert!(r3_req.contains("or their reviewers dropped, which are settled"), "{r3_req}");
    assert!(r3_req.contains("#1 (round 1) src/a.rs:4: Mistaken read"), "{r3_req}");
    assert!(r3_req.contains("#3 (round 1) src/c.rs:2: Foreman mistaken read"), "{r3_req}");
    assert_pr_and_adopted_pr_drop_guards(&mut sim, card, &rc);
}

#[test]
fn branch_foreman_can_drop_a_reviewers_earlier_finding_and_pass() {
    use mork_types::protocol::ErrorCode;

    let mut sim = Sim::new();
    let rc = setup_drop_round_two(&mut sim, "web-1");
    let foreman = format!("{rc}/foreman");
    let sender = Sender::Agent(AgentKey::new(&foreman));
    run_turn(
        &mut sim,
        &format!("{rc}/reviewer-1"),
        &[],
        verdict_reply("review-fail", "Still open", vec![finding("src/a.rs", 4, "#1 Mistaken read")]),
    );
    run_turn(
        &mut sim,
        &format!("{rc}/reviewer-2"),
        &[json!({"resolve": {"card": rc, "n": 2}})],
        verdict_reply("review-pass", "Verified", vec![]),
    );
    let job = sim.turn_started(&foreman);
    for cmd in [
        json!({"resolve": {"card": rc, "n": 1}}),
        json!({"resolve": {"card": rc, "n": 1, "declined": true}}),
        json!({"answer": {"card": rc, "n": 1, "text": "The finding still stands."}}),
    ] {
        assert_eq!(sim.cmd(sender.clone(), cmd).unwrap_err().code, ErrorCode::Buzz);
    }

    let drop = json!({"resolve": {"card": rc, "n": 1, "dropped": "The caller guarantees this value."}});
    let head = sim.state.jobs[&job].head.clone();
    sim.state.jobs.get_mut(&job).unwrap().head = Some(sha("h1"));
    let stale = sim.cmd(sender.clone(), drop.clone()).unwrap_err();
    assert!(stale.message.contains("isn't from a turn of round 2"), "{stale:?}");
    sim.state.jobs.get_mut(&job).unwrap().head = head;
    let result = sim.cmd(sender.clone(), drop).unwrap();
    assert_eq!(result["resolve"], json!({"card": rc, "n": 1, "dropped": true}));
    assert!(sim.cmd(sender, json!({"resolve": {"card": rc, "n": 3}})).is_ok());
    sim.apply(Event::JobEnded {
        id: job,
        end: JobEnd::Finished { reply: Ok(verdict_reply("review-pass", "Clean", vec![])), session: Default::default() },
    });
    assert_eq!(sim.card(&rc).review.unwrap().rounds.last().unwrap().verdict, Some(Verdict::Passed));
    let listed = sim.operator(json!({"findings": {"card": rc}})).unwrap();
    assert_eq!(listed["findings"]["findings"][0]["state"], "dropped");
}

fn assert_pr_and_adopted_pr_drop_guards(sim: &mut Sim, card: &str, rc: &str) {
    use mork_types::action::ActionWhat;
    use mork_types::review::{Thread, ThreadReply};

    // An adopted PR review (`of = Some(card)` and `pr = Some(55)`) keeps PR thread-reply and ReplyComment guards.
    let mut adopted = sim.card(rc);
    adopted.pr = Some(55);
    adopted.review.as_deref_mut().unwrap().raised[0].resolved = false;
    adopted.review.as_deref_mut().unwrap().raised[0].dropped_words = None;
    adopted.review.as_deref_mut().unwrap().raised[0].comment = Some(99);
    sim.state.cards.insert(CardId::new(rc), adopted);

    let err = sim.operator(json!({"resolve": {"card": rc, "n": 1, "dropped": "try without thread"}})).unwrap_err();
    assert!(err.message.contains("no person's reply was read on finding #1's thread"), "{err:?}");

    sim.round_ends(card, &[], &[]);
    let premature = sim.engine_to(rc, "foreman").pop().unwrap().text;
    assert!(!premature.contains("mistaken finding of its own"), "{premature}");

    let mut with_reply = sim.card(rc);
    with_reply.review.as_deref_mut().unwrap().raised[0].thread = Some(Thread {
        replies: vec![ThreadReply { id: 1, by: "colleague".into(), at: "t".into(), text: "Already checked.".into() }],
        resolved: None,
    });
    sim.state.cards.insert(CardId::new(rc), with_reply);
    let ans = sim.operator(json!({"resolve": {"card": rc, "n": 1, "dropped": "That holds."}})).unwrap();
    assert!(ans["resolve"]["action"].is_string(), "{ans}");
    assert!(sim.pending().iter().any(|a| matches!(&a.what, ActionWhat::ReplyComment { pr: 55, comment: 99, .. })));

    let mut pr_entry = sim.card(rc);
    pr_entry.review.as_deref_mut().unwrap().of = None;
    pr_entry.review.as_deref_mut().unwrap().raised[0].resolved = false;
    pr_entry.review.as_deref_mut().unwrap().raised[0].dropped = None;
    pr_entry.review.as_deref_mut().unwrap().raised[0].thread = None;
    sim.state.cards.insert(CardId::new(rc), pr_entry);
    let err = sim.operator(json!({"resolve": {"card": rc, "n": 1, "dropped": "try without thread"}})).unwrap_err();
    assert!(err.message.contains("no person's reply was read on finding #1's thread"), "{err:?}");
}

fn pr_entry(pr: u64, head: &mork_types::Sha) -> mork_types::work::OpenPr {
    mork_types::work::OpenPr {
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

fn settle_pr_fetch(sim: &mut Sim, branch: &str, head: &mork_types::Sha) {
    use mork_types::action::ActionWhat;
    let fetches: Vec<_> = sim
        .pending()
        .into_iter()
        .filter(|a| matches!(&a.what, ActionWhat::Fetch { project, .. } if project == "ex"))
        .collect();
    for a in fetches {
        let base = sha("base1");
        sim.returned(&a.id, Ok(json!({"base_tip": base, "tips": {"master": base, branch: head}})));
    }
}

fn drive_pr_candidate(sim: &mut Sim, rc: &str, commit: &mork_types::Sha, files: &[&str], changed: &[&str]) {
    use mork_types::review::DiffSize;
    use mork_types::work::{CheckRun, Checkout, FinalRun, Made, Purpose};
    let id = sim.open_jobs(|p| matches!(p, Purpose::Candidate { card, .. } if card.as_str() == rc))[0].clone();
    let tree = format!("tree-{commit}");
    let made = Made {
        cargo: false,
        diff_size: Some(DiffSize { lines: 20, files: files.len() as u64 }),
        commit: Some(commit.clone()),
        tree: Some(tree.clone()),
        contents: common::contents(commit.as_str(), files),
        conflicts: Vec::new(),
        into_pushed: false,
        review_changes: Some(common::contents(commit.as_str(), changed)),
    };
    sim.end_job(&id, serde_json::to_value(made).unwrap());
    let check =
        sim.open_jobs(|p| matches!(p, Purpose::TrainRun { card, checks: true, .. } if card.as_str() == rc))[0].clone();
    let at = Checkout { head: Some(commit.clone()), tree: Some(tree), tracked_clean: true, clean: true };
    let run = FinalRun {
        head: commit.clone(),
        before: at.clone(),
        after: at,
        checks: Some(CheckRun {
            head: commit.clone(),
            exit: Some(0),
            report: Some(json!({"status": 0, "findings": [], "base": sha("base1"), "head": commit})),
            failure_output: None,
            folder_commit: "c1".into(),
            folder_dirty: false,
            located: Vec::new(),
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

fn finish_pr_clone(sim: &mut Sim, rc: &str, commit: &mork_types::Sha, threads: Value) {
    use mork_types::work::Purpose;
    let clone = sim.open_jobs(|p| matches!(p, Purpose::Clone { card, .. } if card.as_str() == rc))[0].clone();
    sim.end_job(&clone, json!({"at": commit, "threads": threads}));
}

#[test]
fn pr_reviewer_withdraws_without_a_reply_and_resolves_after_posting() {
    use mork_types::action::ActionWhat;
    use mork_types::protocol::ErrorCode;

    let (rc, foreman, reviewer) = ("pr-ex-5610", "pr-ex-5610/foreman", "pr-ex-5610/reviewer-1");
    let mut sim = Sim::new();
    let mut next_comment = 100;
    let (h1, c1, h2, c2) = (sha("h1"), sha("c1"), sha("h2"), sha("c2"));
    for (head, commit) in [(&h1, &c1), (&h2, &c2)] {
        sim.apply(Event::OpenPrsRead { project: "ex".into(), prs: vec![pr_entry(5610, head)] });
        settle_pr_fetch(&mut sim, "feat-5610", head);
        drive_pr_candidate(&mut sim, rc, commit, &["src/a.rs"], &["src/a.rs"]);
        finish_pr_clone(&mut sim, rc, commit, json!({}));
        if head == &h1 {
            sim.turn_sending(foreman, &[spawn_cmd(rc, "correctness", "Check")], reply("working", "Spawned"));
            run_turn(
                &mut sim,
                reviewer,
                &[],
                verdict_reply("review-fail", "Issue", vec![finding("src/a.rs", 4, "Mistaken")]),
            );
            sim.turn(
                foreman,
                verdict_reply("review-fail", "Issue", vec![finding("src/a.rs", 4, "[reviewer-1] Mistaken")]),
            );
            sim.suite(rc, 0);
            settle_pr_comments(&mut sim, &mut next_comment);
        }
    }
    let drop = json!({"resolve": {"card": rc, "n": 1, "dropped": "The caller already checks this."}});
    let f = Sender::Agent(AgentKey::new(foreman));
    let f_job = sim.turn_started(foreman);
    assert_eq!(sim.cmd(f.clone(), drop.clone()).unwrap_err().code, ErrorCode::Buzz);
    sim.cmd(f, say_cmd(rc, "reviewer-1", "Verify #1")).unwrap();
    sim.apply(Event::JobEnded {
        id: f_job,
        end: JobEnd::Finished { reply: Ok(reply("working", "Tasking the raiser")), session: Default::default() },
    });
    let r_job = sim.turn_started(reviewer);
    let r = Sender::Agent(AgentKey::new(reviewer));
    let answer = json!({"answer": {"card": rc, "n": 1, "text": "The finding still stands."}});
    let err = sim.cmd(r.clone(), answer).unwrap_err();
    assert!(err.message.contains("no person's reply"), "{err:?}");
    let result = sim.cmd(r, drop).unwrap();
    let reply = sim.action_of(|what| matches!(what, ActionWhat::ReplyComment { pr: 5610, comment: 101, body, .. } if body == "The caller already checks this."));
    let resolves = |what: &ActionWhat| matches!(what, ActionWhat::ResolveComment { pr: 5610, comment: 101, .. });
    assert_eq!(result["resolve"]["action"], json!(reply.id));
    assert!(!sim.pending().iter().any(|a| resolves(&a.what)));
    sim.returned(&reply.id, Ok(json!({})));
    sim.action_of(resolves);
    let findings = sim.operator(json!({"findings": {"card": rc}})).unwrap();
    assert_eq!(findings["findings"]["findings"][0]["state"], "dropped");
    sim.apply(Event::JobEnded {
        id: r_job,
        end: JobEnd::Finished {
            reply: Ok(verdict_reply("review-pass", "Withdrawn", vec![])),
            session: Default::default(),
        },
    });
}

fn settle_pr_comments(sim: &mut Sim, next_comment_id: &mut u64) -> Vec<(u64, String, String)> {
    use mork_types::action::ActionWhat;
    let mut replies = Vec::new();
    for a in sim.pending() {
        match &a.what {
            ActionWhat::Comment { file, .. } => {
                let res = if file.is_empty() {
                    json!({})
                } else {
                    *next_comment_id += 1;
                    json!({"id": *next_comment_id})
                };
                sim.returned(&a.id, Ok(res));
            }
            ActionWhat::ReplyComment { comment, commit, body, .. } => {
                replies.push((*comment, commit.short().to_owned(), body.clone()));
                sim.returned(&a.id, Ok(json!({})));
            }
            _ => {}
        }
    }
    sim.settle_actions();
    replies
}

fn finding_with_proof(file: &str, line: i64, summary: &str, proof: &str) -> Value {
    json!({"file": file, "line": line, "summary": summary, "proof": proof})
}

fn setup_still_open_pr_round_one(sim: &mut Sim, rc: &str, foreman: &str, next_id: &mut u64) {
    let (h1, c1) = (sha("h1"), sha("c1"));
    sim.apply(Event::OpenPrsRead { project: "ex".into(), prs: vec![pr_entry(5610, &h1)] });
    settle_pr_fetch(sim, "feat-5610", &h1);
    drive_pr_candidate(sim, rc, &c1, &["src/a.rs"], &["src/a.rs"]);
    finish_pr_clone(sim, rc, &c1, json!({}));
    sim.turn(
        foreman,
        verdict_reply(
            "review-fail",
            "Round 1 findings",
            vec![
                finding_with_proof("src/a.rs", 10, "Old summary 1", "Old proof 1"),
                finding_with_proof("src/a.rs", 20, "Same summary 2", "Old proof 2"),
                finding_with_proof("src/a.rs", 30, "Old summary 3", "Old proof 3"),
                finding_with_proof("src/a.rs", 40, "Old summary 4", "Old proof 4"),
                finding_with_proof("src/a.rs", 50, "Old summary 5", "Old proof 5"),
            ],
        ),
    );
    sim.suite(rc, 0);
    settle_pr_comments(sim, next_id);
}

fn still_open_threads(replies_for_3: Value) -> Value {
    json!({
        "1": {"Ok": {"replies": [], "resolved": null}},
        "2": {"Ok": {"replies": [], "resolved": null}},
        "3": {"Ok": {"replies": replies_for_3, "resolved": null}},
        "4": {"Ok": {"replies": [], "resolved": null}},
        "5": {"Ok": {"replies": [], "resolved": {"by": "colleague", "at": "t1"}}},
    })
}

fn assert_round_two_still_open_replies(sim: &mut Sim, rc: &str, foreman: &str, next_id: &mut u64) {
    let (h2, c2) = (sha("h2"), sha("c2"));
    sim.apply(Event::OpenPrsRead { project: "ex".into(), prs: vec![pr_entry(5610, &h2)] });
    settle_pr_fetch(sim, "feat-5610", &h2);
    drive_pr_candidate(sim, rc, &c2, &["src/a.rs"], &["src/a.rs"]);
    let r3 = json!([{"id": 1, "by": "colleague", "at": "t1", "text": "Fixed now."}]);
    finish_pr_clone(sim, rc, &c2, still_open_threads(r3));
    let r2_req = sim.engine_to(rc, "foreman").pop().unwrap().text;
    assert!(r2_req.contains("Mork posts that explanation on its unresolved thread"), "{r2_req}");
    let findings = vec![
        finding_with_proof(
            "src/a.rs",
            12,
            "#1 Still broken on empty input",
            "The guard only skips null, not empty strings.",
        ),
        finding_with_proof("src/a.rs", 20, "Same summary 2", "Updated proof 2 after retry."),
        finding_with_proof("src/a.rs", 30, "#3 Still fails on cold cache", "Cache miss still bypasses the check."),
    ];
    let answer = json!({"answer": {"card": rc, "n": 3, "text": "Still fails when the cache is cold."}});
    run_turn(sim, foreman, &[answer], verdict_reply("review-fail", "Round 2 findings", findings));
    sim.suite(rc, 0);
    let r2 = settle_pr_comments(sim, next_id);
    let s = h2.short();
    let e1 =
        format!("Still open at {s}.\n\nStill broken on empty input\n\nThe guard only skips null, not empty strings.");
    let e2 = format!("Still open at {s}.\n\nSame summary 2\n\nUpdated proof 2 after retry.");
    assert!(r2.contains(&(101, s.to_owned(), e1)), "{r2:?}");
    assert!(r2.contains(&(102, s.to_owned(), e2)), "{r2:?}");
    assert_eq!(
        r2.iter().filter(|(cid, _, _)| *cid == 103).collect::<Vec<_>>(),
        vec![&(103, s.to_owned(), "Still fails when the cache is cold.".to_owned())]
    );
    assert!(r2.contains(&(104, s.to_owned(), format!("Still open at {s}."))), "{r2:?}");
    assert!(!r2.iter().any(|(cid, _, _)| *cid == 105), "{r2:?}");
}

fn assert_round_three_and_kept_head_replies(sim: &mut Sim, rc: &str, foreman: &str, next_id: &mut u64) {
    let (h3, c3, h4, c4) = (sha("h3"), sha("c3"), sha("h4"), sha("c4"));
    sim.apply(Event::OpenPrsRead { project: "ex".into(), prs: vec![pr_entry(5610, &h3)] });
    settle_pr_fetch(sim, "feat-5610", &h3);
    drive_pr_candidate(sim, rc, &c3, &["src/a.rs"], &["src/a.rs"]);
    let replies_3 = json!([
        {"id": 1, "by": "colleague", "at": "t1", "text": "Fixed now."},
        {"id": 2, "by": "colleague", "at": "t2", "text": "Fixed the cold cache case in h3."}
    ]);
    finish_pr_clone(sim, rc, &c3, still_open_threads(replies_3));
    let r3_req = sim.engine_to(rc, "foreman").pop().unwrap().text;
    assert!(r3_req.contains("raise it again by its number with your updated explanation"), "{r3_req}");
    let finding = finding_with_proof(
        "src/a.rs",
        31,
        "#3 Cold-cache fix still misses warm eviction",
        "Evicting an entry resets the flag but skips the fallback read.",
    );
    sim.turn(foreman, verdict_reply("review-fail", "Round 3 findings", vec![finding]));
    sim.suite(rc, 0);
    let r3 = settle_pr_comments(sim, next_id);
    let s3 = h3.short();
    let e3 = format!(
        "Still open at {s3}.\n\nCold-cache fix still misses warm eviction\n\nEvicting an entry resets the flag but skips the fallback read."
    );
    assert!(r3.contains(&(103, s3.to_owned(), e3)), "{r3:?}");

    // Push h4 with no candidate changes (`gate::keeps`): no round reads h4, so still-open replies stay bare.
    sim.apply(Event::OpenPrsRead { project: "ex".into(), prs: vec![pr_entry(5610, &h4)] });
    settle_pr_fetch(sim, "feat-5610", &h4);
    drive_pr_candidate(sim, rc, &c4, &["src/a.rs"], &[]);
    sim.suite(rc, 0);
    let r4 = settle_pr_comments(sim, next_id);
    assert!(r4.contains(&(103, h4.short().to_owned(), format!("Still open at {}.", h4.short()))), "{r4:?}");
}

#[test]
fn still_open_pr_reply_includes_updated_explanation_and_respects_suppression() {
    const RC: &str = "pr-ex-5610";
    const FOREMAN: &str = "pr-ex-5610/foreman";
    let mut sim = Sim::new();
    let mut next_id = 100;
    setup_still_open_pr_round_one(&mut sim, RC, FOREMAN, &mut next_id);
    assert_round_two_still_open_replies(&mut sim, RC, FOREMAN, &mut next_id);
    assert_round_three_and_kept_head_replies(&mut sim, RC, FOREMAN, &mut next_id);
}

fn setup_recheck_reply(sim: &mut Sim, rc: &str, foreman: &str, reviewer: &str) -> mork_types::Sha {
    let mut next_comment = 100;
    let (h1, h2) = (sha("h1"), sha("h2"));
    for (head, commit) in [(&h1, sha("c1")), (&h2, sha("c2"))] {
        sim.apply(Event::OpenPrsRead { project: "ex".into(), prs: vec![pr_entry(5610, head)] });
        settle_pr_fetch(sim, "feat-5610", head);
        drive_pr_candidate(sim, rc, &commit, &["src/a.rs"], &["src/a.rs"]);
        finish_pr_clone(sim, rc, &commit, still_open_threads(json!([])));
        let summary = if head == &h1 {
            sim.turn_sending(foreman, &[spawn_cmd(rc, "correctness", "Check")], reply("working", "Spawned"));
            sim.turn(reviewer, verdict_reply("review-fail", "Issue", vec![finding("src/a.rs", 4, "Missing guard")]));
            "[reviewer-1] Missing guard"
        } else {
            "[reviewer-1] #1 Missing guard in generated code"
        };
        sim.turn(foreman, verdict_reply("review-fail", "Issue", vec![finding("src/a.rs", 4, summary)]));
        sim.suite(rc, 0);
        if head == &h1 {
            settle_pr_comments(sim, &mut next_comment);
        }
    }
    h2
}

#[test]
fn refused_still_open_reply_returns_to_its_reviewer_for_rewording() {
    use mork_types::action::{ActionStatus, ActionWhat};
    use mork_types::card::Stage;
    use mork_types::work::ActionFailure;

    let (rc, foreman, reviewer) = ("pr-ex-5610", "pr-ex-5610/foreman", "pr-ex-5610/reviewer-1");
    let mut sim = Sim::new();
    let h2 = setup_recheck_reply(&mut sim, rc, foreman, reviewer);
    let refused = sim.action_of(|what| matches!(what, ActionWhat::ReplyComment { comment: 101, .. }));
    let words = "the reply on the PR names an internal term";
    sim.returned(&refused.id, Err(ActionFailure::Internals { words: words.into() }));
    assert_eq!(sim.state.actions[&refused.id].status, ActionStatus::Dropped);
    assert_eq!(sim.card(rc).stage, Stage::Review);
    assert!(sim.owed(reviewer));
    let revised = "The guard also needs to check empty input.";
    let answer = json!({"answer": {"card": rc, "n": 1, "text": revised}});
    assert!(sim.operator(answer.clone()).is_err());
    let prompt = run_turn(&mut sim, reviewer, &[answer], verdict_reply("review-pass", "Reply reworded", vec![]));
    assert!(prompt.contains(words) && prompt.contains("mork ctl answer pr-ex-5610 1"), "{prompt}");
    let replacement = sim.action_of(|what| matches!(what, ActionWhat::ReplyComment { comment: 101, .. }));
    assert_ne!(replacement.id, refused.id);
    assert!(matches!(
        &replacement.what,
        ActionWhat::ReplyComment { commit, body, .. }
            if commit == &h2 && body == &format!("Still open at {}.\n\n{revised}", h2.short())
    ));
    assert_eq!(sim.card(rc).stage, Stage::Review);
    assert!(!sim.owed(foreman), "a corrected reply needs no foreman turn while it posts");
    assert!(sim.messages(rc).iter().any(|m| m.text.contains("passed its topic: Reply reworded")));
    sim.returned(&replacement.id, Ok(json!({})));
    let card = sim.card(rc);
    assert_eq!(card.stage, Stage::Done);
    let finding = &card.review.unwrap().raised[0];
    assert!(!finding.resolved && finding.answer.is_none());
}

fn setup_other_prior_kept_round_two(sim: &mut Sim, card: &str) -> String {
    let rc = start_round_one(sim, card, "h1");
    let foreman = format!("{rc}/foreman");
    sim.turn_sending(
        &foreman,
        &[
            spawn_cmd(&rc, "correctness and tests", "Check correctness"),
            spawn_cmd(&rc, "design and simplicity", "Check design"),
        ],
        reply("working", "Spawned round 1"),
    );
    let r1 = format!("{rc}/reviewer-1");
    let r2 = format!("{rc}/reviewer-2");
    let p1_r1 = run_turn(sim, &r1, &[], verdict_reply("review-fail", "Bug", vec![finding("src/a.rs", 10, "ttl bug")]));
    assert!(!p1_r1.contains("## Other prior-round kept findings"), "round 1 saw other findings: {p1_r1}");
    run_turn(sim, &r2, &[], verdict_reply("review-pass", "Clean", vec![]));

    sim.round_ends(
        card,
        &[],
        &[
            finding("src/a.rs", 10, "[reviewer-1] Enforce Redis TTL on session keys"),
            finding("src/b.rs", 20, "Cap ONNX intra-op thread count"),
            finding("src/c.rs", 30, "[reviewer-1] Declined style complaint"),
            finding("src/d.rs", 40, "[reviewer-2] Mistaken design finding"),
            finding("src/e.rs", 50, "[reviewer-1] Withdrawn parser finding"),
        ],
    );
    resubmit_after_triage(sim, card, "h2", &["3"]);

    // Seed a withdrawal without a replan so the plan cutoff cannot hide it.
    let mut review_card = sim.card(&rc);
    let withdrawn = review_card.review.as_deref_mut().unwrap().raised.iter_mut().find(|f| f.n == 5).unwrap();
    withdrawn.resolved = true;
    withdrawn.withdrawn = true;
    sim.state.cards.insert(CardId::new(&rc), review_card);

    // Drop #4 before tasking round 2 reviewers; spawn a new reviewer-3 on round 2.
    sim.turn_sending(
        &foreman,
        &[
            json!({"resolve": {"card": rc, "n": 4, "dropped": "Mistaken on re-read"}}),
            say_cmd(&rc, "reviewer-1", "Verify #1 and check round 2"),
            say_cmd(&rc, "reviewer-2", "Check round 2 design"),
            spawn_cmd(&rc, "performance", "Check performance"),
        ],
        reply("working", "Tasked round 2"),
    );
    rc
}

fn assert_round_three_and_afresh_other_kept(sim: &mut Sim, card: &str, rc: &str) {
    let foreman = format!("{rc}/foreman");
    let r2 = format!("{rc}/reviewer-2");
    sim.round_ends(card, &[], &[finding("src/b.rs", 20, "#2 Cap ONNX intra-op thread count")]);
    resubmit_after_triage(sim, card, "h3", &[]);
    sim.turn_sending(&foreman, &[say_cmd(rc, "reviewer-2", "Check round 3")], reply("working", "Tasked round 3"));
    let p2_r3 = run_turn(sim, &r2, &[], verdict_reply("review-pass", "Clean", vec![]));
    assert_contains_all(
        &p2_r3,
        &[
            "## Other prior-round kept findings",
            "- Round 1 (resolved) src/a.rs:10: Enforce Redis TTL on session keys",
            "- Round 1 (open) src/b.rs:20: Cap ONNX intra-op thread count",
        ],
    );

    // Sending the card back to brief sets afresh and excludes pre-replan findings.
    sim.round_ends(card, &[], &[finding("src/b.rs", 20, "#2 Still open")]);
    sim.suite(card, 0);
    sim.operator(json!({"brief": {"card": card, "words": "Replan"}})).unwrap();
    sim.settle_actions();
    replan_and_ask_next_round(sim, card, "h4");
    sim.turn_sending(&foreman, &[say_cmd(rc, "reviewer-2", "Check after replan")], reply("working", "Tasked"));
    let p2_r4 = run_turn(sim, &r2, &[], verdict_reply("review-pass", "Clean", vec![]));
    assert!(!p2_r4.contains("## Other prior-round kept findings"), "pre-afresh findings leaked: {p2_r4}");

    sim.round_ends(card, &[], &[finding("src/b.rs", 21, "#2 Still open after replan")]);
    resubmit_after_triage(sim, card, "h5", &[]);
    sim.turn_sending(&foreman, &[say_cmd(rc, "reviewer-2", "Check round 5")], reply("working", "Tasked"));
    let p2_r5 = run_turn(sim, &r2, &[], verdict_reply("review-pass", "Clean", vec![]));
    assert_contains_all(
        &p2_r5,
        &["## Other prior-round kept findings", "- Round 1 (open) src/b.rs:21: Still open after replan"],
    );
    assert!(!p2_r5.contains("Enforce Redis TTL on session keys"), "unrelated pre-afresh finding leaked: {p2_r5}");
}

#[test]
fn round_two_plus_reviewers_see_unattributed_other_prior_kept_findings() {
    let mut sim = Sim::new();
    let rc = setup_other_prior_kept_round_two(&mut sim, "web-4");
    let (r1, r2, r3) = (format!("{rc}/reviewer-1"), format!("{rc}/reviewer-2"), format!("{rc}/reviewer-3"));

    // Check peer findings before reviewer-1 verifies its fix.
    let p2_r2 = run_turn(&mut sim, &r2, &[], verdict_reply("review-pass", "Clean design", vec![]));
    assert_contains_all(
        &p2_r2,
        &[
            "## Other prior-round kept findings",
            "- Round 1 (open) src/a.rs:10: Enforce Redis TTL on session keys",
            "- Round 1 (open) src/b.rs:20: Cap ONNX intra-op thread count",
        ],
    );
    assert!(!p2_r2.contains("Declined style complaint") && !p2_r2.contains("Withdrawn parser finding"), "{p2_r2}");
    assert!(!p2_r2.contains("reviewer-1") && !p2_r2.contains("correctness and tests"), "{p2_r2}");
    assert!(!p2_r2.contains("#1") && !p2_r2.contains("#2"), "{p2_r2}");

    // Returning reviewer-1 sees foreman's #2 unattributed, not its own #1 or dropped #4.
    let p1_r2 = run_turn(
        &mut sim,
        &r1,
        &[json!({"resolve": {"card": rc, "n": 1}})],
        verdict_reply("review-pass", "Fixed #1", vec![]),
    );
    assert_contains_all(
        &p1_r2,
        &["## Other prior-round kept findings", "- Round 1 (open) src/b.rs:20: Cap ONNX intra-op thread count"],
    );
    assert!(!p1_r2.contains("- Round 1 (open) src/a.rs:10"), "own finding duplicated in other section: {p1_r2}");
    assert!(!p1_r2.contains("Mistaken design finding"), "dropped finding leaked: {p1_r2}");
    assert!(!p1_r2.contains("#2"), "other finding number leaked: {p1_r2}");

    // Newly spawned reviewer-3 on round 2 gets Other prior-round kept findings without Your earlier rounds.
    let p3_r2 = run_turn(&mut sim, &r3, &[], verdict_reply("review-pass", "Clean perf", vec![]));
    assert!(!p3_r2.contains("## Your earlier rounds"), "new round 2 reviewer saw Your earlier rounds: {p3_r2}");
    assert_contains_all(
        &p3_r2,
        &[
            "## Other prior-round kept findings",
            "- Round 1 (resolved) src/a.rs:10: Enforce Redis TTL on session keys",
            "- Round 1 (open) src/b.rs:20: Cap ONNX intra-op thread count",
        ],
    );
    assert!(!p3_r2.contains("Declined style complaint") && !p3_r2.contains("Mistaken design finding"), "{p3_r2}");

    assert_round_three_and_afresh_other_kept(&mut sim, "web-4", &rc);
}

// A PR review's first round, its one reviewer's finding taken into the foreman's verdict as `verdict`.
fn pr_round_one_verdict(sim: &mut Sim, rc: &str, verdict: Value) -> mork_core::decide::Decision {
    let (foreman, reviewer) = (format!("{rc}/foreman"), format!("{rc}/reviewer-1"));
    let (h1, c1) = (sha("h1"), sha("c1"));
    sim.apply(Event::OpenPrsRead { project: "ex".into(), prs: vec![pr_entry(5610, &h1)] });
    settle_pr_fetch(sim, "feat-5610", &h1);
    drive_pr_candidate(sim, rc, &c1, &["src/a.rs"], &["src/a.rs"]);
    finish_pr_clone(sim, rc, &c1, json!({}));
    sim.turn_sending(&foreman, &[spawn_cmd(rc, "correctness", "Check")], reply("working", "Spawned"));
    sim.turn(&reviewer, verdict_reply("review-fail", "Issue", vec![finding("src/a.rs", 4, "Missing guard")]));
    sim.turn(&foreman, verdict)
}

fn refusals(sim: &Sim) -> Vec<String> {
    sim.journal.iter().filter(|(_, k, _, _)| k == "reply.refused").map(|(_, _, _, d)| d["reason"].to_string()).collect()
}

fn refuse_finding_comment(sim: &mut Sim, rc: &str) -> mork_types::ActionId {
    use mork_types::action::ActionWhat;
    use mork_types::work::ActionFailure;

    sim.config.internals.hide = true;
    let found = finding_with_proof("src/a.rs", 4, "[reviewer-1] Missing guard", "Run the proof in proofs/round-1.");
    pr_round_one_verdict(sim, rc, verdict_reply("review-fail", "Issue", vec![found]));
    assert!(refusals(sim).is_empty(), "a clean verdict is never sent back");
    sim.suite(rc, 0);
    let refused = sim.action_of(|what| matches!(what, ActionWhat::Comment { file, .. } if file == "src/a.rs"));
    let words = "internals: `mork` in the comment on the PR at src/a.rs:4";
    sim.returned(&refused.id, Err(ActionFailure::Internals { words: words.into() }));
    refused.id
}

#[test]
fn refused_finding_comment_is_reworded_by_its_foreman_and_posted_again() {
    use mork_types::action::{ActionStatus, ActionWhat};
    use mork_types::card::Stage;
    use mork_types::protocol::ErrorCode;

    let (rc, foreman) = ("pr-ex-5610", "pr-ex-5610/foreman");
    let mut sim = Sim::new();
    let refused = refuse_finding_comment(&mut sim, rc);
    assert_eq!(sim.state.actions[&refused].status, ActionStatus::Dropped);
    assert_eq!(sim.card(rc).stage, Stage::Review);
    assert!(sim.card(rc).review.unwrap().reword.contains_key(&1));
    assert!(sim.owed(foreman));

    let posted = sim.operator(json!({"post": {"card": rc}})).unwrap();
    assert_eq!(posted["post"]["comments"], 0);
    assert_eq!(sim.card(rc).review.unwrap().raised[0].action.as_ref(), Some(&refused));

    let reword =
        json!({"reword": {"card": rc, "n": 1, "summary": "Missing guard on empty input", "proof": "Run the test."}});
    let by_reviewer = sim.cmd(Sender::Agent(AgentKey::new("pr-ex-5610/reviewer-1")), reword.clone());
    assert_eq!(by_reviewer.unwrap_err().code, ErrorCode::Buzz);
    let prompt = run_turn(&mut sim, foreman, &[reword], reply("working", "Reworded"));
    assert_contains_all(
        &prompt,
        &["Finding #1's comment was refused", "mork ctl reword pr-ex-5610 1", "mork ctl findings pr-ex-5610 --full"],
    );

    let again = sim.action_of(|what| matches!(what, ActionWhat::Comment { file, .. } if file == "src/a.rs"));
    assert_ne!(again.id, refused);
    let ActionWhat::Comment { body, line, .. } = &again.what else { panic!("{again:?}") };
    assert_eq!((body.as_str(), *line), ("Missing guard on empty input\n\nRun the test.", 4));
    let card = sim.card(rc);
    assert_eq!(card.stage, Stage::Review);
    let raised = &card.review.as_ref().unwrap().raised[0];
    assert_eq!((raised.summary.as_str(), raised.action.as_ref()), ("Missing guard on empty input", Some(&again.id)));
    assert_eq!(card.findings[0].summary, "Missing guard on empty input");
    sim.returned(&again.id, Ok(json!({"id": 101})));
    assert_eq!(sim.card(rc).stage, Stage::Done);
}

// fac-929: a finding whose comment was refused never posted, so it has no thread; the operator or an
// orchestrator drops it with nothing posted, and the review card waiting on its reword completes.
#[test]
fn a_refused_never_posted_finding_is_dropped_without_a_thread_reply() {
    use mork_types::action::ActionWhat;
    use mork_types::card::Stage;

    let rc = "pr-ex-5610";
    for from in [Sender::Operator, Sender::Orchestrator("ex".into())] {
        let mut sim = Sim::new();
        refuse_finding_comment(&mut sim, rc);
        let drop = json!({"resolve": {"card": rc, "n": 1, "dropped": "The guard is upstream."}});
        let answer = sim.cmd(from.clone(), drop).unwrap();
        assert_eq!(answer["resolve"]["dropped"], true, "{from:?}: {answer}");
        assert!(!sim.pending().iter().any(|a| matches!(a.what, ActionWhat::ReplyComment { .. })), "{from:?}");
        let card = sim.card(rc);
        let review = card.review.as_ref().unwrap();
        assert!(review.reword.is_empty(), "{from:?}");
        assert_eq!(review.raised[0].dropped_words.as_deref(), Some("The guard is upstream."), "{from:?}");
        let findings = sim.operator(json!({"findings": {"card": rc}})).unwrap();
        assert_eq!(findings["findings"]["findings"][0]["state"], "dropped", "{from:?}");
        assert_eq!(card.stage, Stage::Done, "{from:?}");
    }
}

#[test]
fn refused_non_finding_comment_leaves_a_notice_and_finishes_the_review() {
    use mork_types::action::{ActionStatus, ActionWhat};
    use mork_types::card::Stage;
    use mork_types::work::ActionFailure;

    let rc = "pr-ex-5610";
    let mut sim = Sim::new();
    pr_round_one_verdict(&mut sim, rc, verdict_reply("review-pass", "No findings", vec![]));
    sim.suite(rc, 0);
    let refused = sim.action_of(|what| {
        matches!(what, ActionWhat::Comment { file, body, .. }
        if file.is_empty() && body == "No findings.")
    });
    assert_eq!(sim.card(rc).stage, Stage::Review);
    let words = "the outward check refused the result comment";
    sim.returned(&refused.id, Err(ActionFailure::Internals { words: words.into() }));

    assert_eq!(sim.state.actions[&refused.id].status, ActionStatus::Dropped);
    assert_eq!(sim.card(rc).stage, Stage::Done);
    let messages = sim.messages(rc);
    assert!(messages.iter().any(|m| m.text.contains("A PR comment was refused and skipped") && m.text.contains(words)));
    assert!(!messages.iter().any(|m| m.headline == "Reword a comment"));
    assert!(!sim.owed("pr-ex-5610/foreman"));
}

#[test]
fn pr_verdict_whose_finding_the_hide_list_refuses_is_sent_back_once() {
    use mork_types::review::Verdict;

    let (rc, foreman) = ("pr-ex-5610", "pr-ex-5610/foreman");
    let mut sim = Sim::new();
    sim.config.internals.hide = true;
    let leaky = finding_with_proof("src/a.rs", 4, "[reviewer-1] Missing guard", "See .git/mork/proofs/round-1/a.rs.");
    pr_round_one_verdict(&mut sim, rc, verdict_reply("review-fail", "Issue", vec![leaky.clone()]));
    let refused = refusals(&sim);
    assert_eq!(refused.len(), 1);
    assert!(refused[0].contains("Finding 1 (src/a.rs:4) would be refused as a PR comment: `mork`"), "{refused:?}");
    assert!(sim.owed(foreman));
    assert!(sim.card(rc).review.unwrap().rounds[0].verdict.is_none());

    let prompt = run_turn(&mut sim, foreman, &[], verdict_reply("review-fail", "Issue", vec![leaky]));
    assert!(prompt.contains("repeat the verdict to keep it as it is"), "{prompt}");
    assert_eq!(refusals(&sim).len(), 1, "the correction is accepted whatever it holds");
    assert_eq!(sim.card(rc).review.unwrap().rounds[0].verdict, Some(Verdict::Failed));
}

// fac-939: a reviewer's candidate passed its checks before the round, so `--checks` is refused; `--run` stays open.
#[test]
fn a_reviewer_is_refused_checks_but_leased_a_run() {
    let mut sim = Sim::new();
    let rc = start_round_one(&mut sim, "web-1", "h1");
    sim.turn_sending(&format!("{rc}/foreman"), &[spawn_cmd(&rc, "tests", "Review tests")], reply("working", "Review"));
    let reviewer = Sender::Agent(AgentKey::new(format!("{rc}/reviewer-1")));
    let lease = |kind: &str| json!({"test.lease": {"kind": kind, "command": ["cargo", "test"]}});
    let refused = sim.cmd(reviewer.clone(), lease("checks")).unwrap_err();
    assert_eq!(refused.message, mork_core::queue::leases::REVIEWER_CHECKS);
    assert!(sim.cmd(reviewer, lease("run")).unwrap()["lease"]["id"].is_string());
}

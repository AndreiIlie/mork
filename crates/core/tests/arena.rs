// fac-836: an Arena match's transitions in memory, from its resolved start to the verdict or a cancel, and the
// install's own rows laid over the shipped table.

// why: test code: a failed unwrap is the test failing.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::float_cmp)]

mod common;

use common::Sim;
use mork_core::agents::choice::{self, Why};
use mork_core::arena::Step;
use mork_core::decide::Event;
use mork_types::arena::{
    CheckFinding, Checks, End, Judging, Match, Pair, Score, SideName, Standing, Status, Submission, Suite, Task, Vote,
};
use mork_types::choice::{Difficulty, Rating, Scores, Topic};
use mork_types::protocol::ErrorCode;
use mork_types::state::Sender;
use serde_json::{Value, json};

const SOL: &str = "codex gpt-6.2-sol xhigh";
const OPUS: &str = "claude claude-opus-5-5 high";

fn pair(words: &str) -> Pair {
    Pair::parse(words).unwrap()
}

// The harness's table, with Opus scored for UI at `elo` and two dollars a task; Sol is there at 1000 and one dollar.
fn sim(elo: f64) -> Sim {
    let mut s = Sim::new();
    let opus = json!({"seat": "builder.ui", "cli": "claude", "model": "claude-opus-5-5", "effort": "high",
                      "elo": elo, "price": 2});
    s.scores = common::scores_with(&[opus]);
    s
}

fn task() -> Task {
    Task {
        project: "web".into(),
        card: "web-1".into(),
        title: "Filter the usage page".into(),
        deliverable: 1,
        name: "Project filter".into(),
        topic: Topic::Ui,
        rating: Rating::of_tenths(35).unwrap(),
        start: "start1".into(),
        landed_ms: 1,
        tasks: vec!["Add the filter".into()],
    }
}

fn start(s: &mut Sim, a: &str, b: &str) -> Result<Value, mork_types::protocol::ErrorBody> {
    let step = Step::Start { task: task(), a: pair(a), b: pair(b), request: "Build the project filter.".into() };
    s.apply(Event::Arena(Box::new(step))).answer.unwrap()
}

fn submission(end: End, head: Option<&str>, cost_micros: u64, cost_unknown: bool) -> Submission {
    let head = head.map(str::to_owned);
    Submission { end, head, files: 2, added: 30, removed: 4, cost_micros, cost_unknown, ms: 60_000 }
}

fn step(s: &mut Sim, step: Step) -> Option<Result<Value, mork_types::protocol::ErrorBody>> {
    s.apply(Event::Arena(Box::new(step))).answer
}

// Side `side` of match-1 submits, then its checks and suite pass.
fn finish(s: &mut Sim, side: SideName, submitted: Submission) {
    let id = "match-1".to_owned();
    assert_eq!(step(s, Step::Submitted { id: id.clone(), side, submission: submitted }), None);
    let checks = Checks::Ran { passed: true, findings: Vec::new() };
    assert_eq!(step(s, Step::Checked { id: id.clone(), side, checks }), None);
    let suite = Suite::Ran { passed: true, failures: Vec::new(), tail: Vec::new(), tests: Some(12) };
    assert_eq!(step(s, Step::Tested { id, side, suite }), None);
}

// match-1, Opus as side A and Sol as side B, both built at `cost_a` and three dollars.
fn to_judge(elo: f64, cost_a: u64) -> Sim {
    let mut s = sim(elo);
    start(&mut s, OPUS, SOL).unwrap();
    finish(&mut s, SideName::A, submission(End::Built, Some("headA"), cost_a, false));
    finish(&mut s, SideName::B, submission(End::Built, Some("headB"), 3_000_000, false));
    assert_eq!(s.state.matches["match-1"].status(), Status::ToJudge);
    s
}

fn the(s: &Sim) -> &Match {
    &s.state.matches["match-1"]
}

fn own(s: &Sim, words: &str) -> Score {
    s.state.scores[&pair(words).key(Topic::Ui)].clone()
}

fn verdict(s: &mut Sim, vote: &str) -> Result<Value, mork_types::protocol::ErrorBody> {
    s.operator(json!({"arena.verdict": {"match": "match-1", "verdict": vote}}))
}

fn refused(r: Result<Value, mork_types::protocol::ErrorBody>, words: &str) {
    let e = r.unwrap_err();
    assert!(e.message.contains(words), "{}", e.message);
}

#[test]
fn a_start_numbers_its_match_and_builds_both_sides_hidden_in_its_answer() {
    let mut s = sim(1000.0);
    assert_eq!(start(&mut s, OPUS, SOL).unwrap(), json!({"arena.start": {"match": "match-1"}}));
    let m = the(&s);
    assert_eq!(
        (m.a.pair.clone(), m.b.pair.clone(), m.status(), m.submitted()),
        (pair(OPUS), pair(SOL), Status::Building, 0)
    );
    assert_eq!(start(&mut s, SOL, OPUS).unwrap()["arena.start"]["match"], "match-2");
    let row = s.journal.iter().find(|(_, kind, _, _)| kind == "arena.start").unwrap();
    assert_eq!((row.2.clone(), row.3["a"]["model"].clone()), (None, json!("claude-opus-5-5")));
    refused(start(&mut s, SOL, SOL), "the same model and effort");
    let unscored = start(&mut s, SOL, "claude claude-sonnet-5-5 high").unwrap_err();
    assert!(unscored.message.contains("A pair has no score for `builder.ui`"), "{}", unscored.message);
    assert!(!unscored.message.contains("sonnet") && !unscored.message.contains("sol"), "{}", unscored.message);
    assert_eq!(s.state.matches.len(), 2);
}

#[test]
fn a_start_refuses_a_model_the_catalog_dropped_though_its_own_row_still_scores_it() {
    let mut s = sim(1000.0);
    let retired = "codex gpt-5-retired xhigh";
    let earned = Score::of(&pair(retired).key(Topic::Ui), Standing { elo: 2000.0, price: 0.5, matches: 6 });
    s.scores = s.scores.overlay([&earned]);
    assert!(s.scores.row(&pair(retired).key(Topic::Ui)).is_some());
    for (a, b) in [(retired, OPUS), (OPUS, retired)] {
        let e = start(&mut s, a, b).unwrap_err();
        assert!(e.message.contains("no longer offers on its CLI"), "{}", e.message);
        assert!(!e.message.contains("retired") && !e.message.contains("opus"), "{}", e.message);
    }
    assert!(s.state.matches.is_empty() && !s.journal.iter().any(|(_, kind, _, _)| kind == "arena.start"));
    assert_eq!(start(&mut s, OPUS, SOL).unwrap()["arena.start"]["match"], "match-1");
}

#[test]
fn sides_submit_once_then_check_then_test_until_the_match_waits_for_judges() {
    let mut s = sim(1000.0);
    start(&mut s, OPUS, SOL).unwrap();
    let id = || "match-1".to_owned();
    let early = Checks::Unrun { why: "no head yet".into() };
    assert!(step(&mut s, Step::Checked { id: id(), side: SideName::A, checks: early }).unwrap().is_err());
    let built = submission(End::Built, Some("headA"), 1_000_000, false);
    assert_eq!(step(&mut s, Step::Submitted { id: id(), side: SideName::A, submission: built.clone() }), None);
    assert_eq!((the(&s).status(), the(&s).submitted()), (Status::Building, 1));
    assert!(step(&mut s, Step::Submitted { id: id(), side: SideName::A, submission: built }).unwrap().is_err());
    let suite = Suite::Unrun { why: "no slot".into() };
    assert!(step(&mut s, Step::Tested { id: id(), side: SideName::A, suite }).unwrap().is_err());
    let finding = CheckFinding { at: "src/a.rs:3".into(), words: "an unwrap outside tests".into() };
    let checks = Checks::Ran { passed: false, findings: vec![finding] };
    assert_eq!(step(&mut s, Step::Checked { id: id(), side: SideName::A, checks: checks.clone() }), None);
    let nothing = submission(End::Blocked, None, 0, true);
    assert_eq!(step(&mut s, Step::Submitted { id: id(), side: SideName::B, submission: nothing }), None);
    assert_eq!((the(&s).status(), the(&s).submitted()), (Status::Checking, 2));
    assert!(step(&mut s, Step::Checked { id: id(), side: SideName::B, checks }).unwrap().is_err());
    let suite =
        Suite::Ran { passed: false, failures: vec!["tests/a.rs · filters".into()], tail: Vec::new(), tests: None };
    assert_eq!(step(&mut s, Step::Tested { id: id(), side: SideName::A, suite: suite.clone() }), None);
    assert_eq!((the(&s).status(), the(&s).a.suite.clone()), (Status::ToJudge, Some(suite)));
}

#[test]
fn judges_come_once_results_are_in_each_pair_once_and_their_vote_is_advice() {
    let mut s = sim(1000.0);
    start(&mut s, OPUS, SOL).unwrap();
    let invite = |s: &mut Sim, cli: &str, model: &str, effort: &str| {
        s.operator(json!({"arena.judge": {"match": "match-1", "cli": cli, "model": model, "effort": effort}}))
    };
    refused(invite(&mut s, "claude", "claude-opus-5-5", "xhigh"), "isn't ready for judges");
    finish(&mut s, SideName::A, submission(End::Built, Some("headA"), 1, false));
    finish(&mut s, SideName::B, submission(End::Built, Some("headB"), 1, false));
    assert_eq!(invite(&mut s, "claude", "gpt-6.2-sol", "high").unwrap_err().code, ErrorCode::Invalid);
    assert_eq!(invite(&mut s, "agy", "claude-opus-5-5", "xhigh").unwrap_err().code, ErrorCode::Invalid);
    invite(&mut s, "claude", "claude-opus-5-5", "xhigh").unwrap();
    invite(&mut s, "codex", "gpt-6.2-sol", "high").unwrap();
    refused(invite(&mut s, "claude", "claude-opus-5-5", "xhigh"), "already a judge of match-1");
    let judge = pair("claude claude-opus-5-5 xhigh");
    let vote = Judging::Voted { vote: Vote::B, reason: "B keeps the address".into() };
    assert_eq!(step(&mut s, Step::Judged { id: "match-1".into(), judge: judge.clone(), state: vote.clone() }), None);
    assert!(step(&mut s, Step::Judged { id: "match-1".into(), judge, state: vote.clone() }).unwrap().is_err());
    let states: Vec<Judging> = the(&s).judges.iter().map(|j| j.state.clone()).collect();
    assert_eq!(states, [vote.clone(), Judging::Judging]);
    assert!(s.state.scores.is_empty(), "a vote moves no score");
    verdict(&mut s, "a").unwrap();
    let states: Vec<Judging> = the(&s).judges.iter().map(|j| j.state.clone()).collect();
    assert_eq!(states, [vote, Judging::Stopped]);
}

#[test]
fn a_verdict_moves_both_elo_at_k32_and_makes_each_row_from_its_shipped_one() {
    let mut s = to_judge(1000.0, 1_000_000);
    refused(verdict(&mut s, "both"), "isn't a verdict");
    assert_eq!(verdict(&mut s, "a").unwrap(), json!({"arena.verdict": {"match": "match-1", "verdict": "a"}}));
    let (opus, sol) = (own(&s, OPUS), own(&s, SOL));
    assert_eq!((opus.elo, opus.matches, sol.elo, sol.matches), (1016.0, 1, 984.0, 1));
    // Each built side's whole cost blends a quarter in: Opus's two dollars and one, Sol's one and three.
    assert_eq!((opus.price, sol.price), (0.25 * 1.0 + 0.75 * 2.0, 0.25 * 3.0 + 0.75 * 1.0));
    let v = the(&s).verdict.clone().unwrap();
    assert_eq!((v.a.before.elo, v.a.after.elo, v.a.blended, the(&s).status()), (1000.0, 1016.0, true, Status::Judged));
    let row = &s.journal.iter().find(|(_, kind, _, _)| kind == "arena.verdict").unwrap().3;
    assert_eq!((row["a"]["before"]["elo"].clone(), row["b"]["after"]["matches"].clone()), (json!(1000.0), json!(1)));
    refused(verdict(&mut s, "b"), "match-1 is judged");
    refused(s.operator(json!({"arena.cancel": {"match": "match-1"}})), "match-1 is judged");
}

#[test]
fn a_tie_moves_the_stronger_pair_down_and_a_second_match_reads_the_install_row() {
    let mut s = to_judge(1200.0, 1_000_000);
    verdict(&mut s, "tie").unwrap();
    let expected = 1.0 / (1.0 + 10f64.powf(-200.0 / 400.0));
    let (opus, sol) = (own(&s, OPUS), own(&s, SOL));
    assert!((opus.elo - (1200.0 + 32.0 * (0.5 - expected))).abs() < 1e-9, "{}", opus.elo);
    assert!((sol.elo - (1000.0 + 32.0 * (0.5 - (1.0 - expected)))).abs() < 1e-9, "{}", sol.elo);
    assert!(opus.elo < 1200.0 && sol.elo > 1000.0);
    // The engine lays the rows again; the next match starts from them, not from the shipped Elo.
    let shipped = s.scores.clone();
    s.scores = shipped.overlay(s.state.scores.values());
    start(&mut s, OPUS, SOL).unwrap();
    let id = || "match-2".to_owned();
    for side in SideName::BOTH {
        let built = submission(End::Built, Some("head"), 1_000_000, false);
        step(&mut s, Step::Submitted { id: id(), side, submission: built });
        step(&mut s, Step::Checked { id: id(), side, checks: Checks::Unrun { why: "cut twice".into() } });
        step(&mut s, Step::Tested { id: id(), side, suite: Suite::Unrun { why: "cut twice".into() } });
    }
    s.operator(json!({"arena.verdict": {"match": "match-2", "verdict": "b"}})).unwrap();
    let v = s.state.matches["match-2"].verdict.clone().unwrap();
    assert_eq!((v.a.before.elo, v.a.before.matches, v.a.after.matches), (opus.elo, 1, 2));
    assert!(v.b.after.elo > sol.elo);
}

#[test]
fn only_a_built_side_with_every_cost_known_blends_its_price() {
    let mut s = sim(1000.0);
    start(&mut s, OPUS, SOL).unwrap();
    finish(&mut s, SideName::A, submission(End::Blocked, Some("headA"), 9_000_000, false));
    finish(&mut s, SideName::B, submission(End::Built, Some("headB"), 9_000_000, true));
    verdict(&mut s, "b").unwrap();
    let (opus, sol) = (own(&s, OPUS), own(&s, SOL));
    assert_eq!((opus.price, sol.price, opus.elo, sol.elo), (2.0, 1.0, 984.0, 1016.0));
    let v = the(&s).verdict.clone().unwrap();
    assert_eq!((v.a.blended, v.b.blended), (false, false));
    let failed = submission(End::Failed, Some("h"), 1, false);
    assert_eq!(failed.blendable(), None);
    assert_eq!(submission(End::Built, Some("h"), 2_500_000, false).blendable(), Some(2.5));
}

#[test]
fn a_cancel_stops_judges_and_moves_no_score_and_nothing_moves_it_after() {
    let mut s = to_judge(1000.0, 1);
    let judge = json!({"arena.judge": {"match": "match-1", "cli": "codex", "model": "gpt-6.2-sol", "effort": "high"}});
    s.operator(judge).unwrap();
    assert_eq!(s.operator(json!({"arena.cancel": {"match": "match-1"}})).unwrap()["arena.cancel"]["match"], "match-1");
    assert_eq!((the(&s).status(), the(&s).judges[0].state.clone()), (Status::Cancelled, Judging::Stopped));
    assert!(s.state.scores.is_empty());
    refused(verdict(&mut s, "a"), "match-1 was cancelled");
    refused(s.operator(json!({"arena.cancel": {"match": "match-1"}})), "match-1 was cancelled");
    refused(s.operator(json!({"arena.cancel": {"match": "match-7"}})), "There is no match `match-7`");
    assert!(
        s.journal
            .iter()
            .any(|(_, kind, card, row)| kind == "arena.cancel" && card.is_none() && row["match"] == "match-1")
    );
}

// Both sides of match `id` built for a dollar each, their checks and suites passed.
fn both_built(s: &mut Sim, id: &str) {
    for side in SideName::BOTH {
        let submission = submission(End::Built, Some("head"), 1_000_000, false);
        assert_eq!(step(s, Step::Submitted { id: id.into(), side, submission }), None);
        let checks = Checks::Ran { passed: true, findings: Vec::new() };
        assert_eq!(step(s, Step::Checked { id: id.into(), side, checks }), None);
        let suite = Suite::Ran { passed: true, failures: Vec::new(), tail: Vec::new(), tests: None };
        assert_eq!(step(s, Step::Tested { id: id.into(), side, suite }), None);
    }
}

#[test]
fn a_ready_verdict_on_a_pair_whose_shipped_row_is_gone_moves_its_own_row() {
    let mut s = to_judge(1000.0, 1_000_000);
    verdict(&mut s, "a").unwrap();
    let first = own(&s, OPUS);
    s.scores = s.scores.overlay(s.state.scores.values());
    start(&mut s, OPUS, SOL).unwrap();
    both_built(&mut s, "match-2");
    // A release drops Opus's shipped row while match-2 waits: its own row still scores it.
    s.scores = common::scores().overlay(s.state.scores.values());
    assert_eq!(s.scores.row(&pair(OPUS).key(Topic::Ui)).unwrap().shipped, None);
    s.operator(json!({"arena.verdict": {"match": "match-2", "verdict": "a"}})).unwrap();
    let v = s.state.matches["match-2"].verdict.clone().unwrap();
    assert_eq!((v.a.before.elo, v.a.before.matches, v.a.after.matches), (first.elo, 1, 2));
    assert_eq!((own(&s, OPUS).elo, own(&s, OPUS).matches), (v.a.after.elo, 2));
    assert!(v.a.after.elo > first.elo);
}

#[test]
fn a_ready_verdict_on_a_pair_with_no_row_moves_from_its_start_standing_and_makes_its_first_row() {
    let mut s = to_judge(1200.0, 1_000_000);
    let at_start = Standing { elo: 1200.0, price: 2.0, matches: 0 };
    assert_eq!((the(&s).a.start, the(&s).b.start.elo), (at_start, 1000.0));
    // A release drops Opus's shipped row before its first verdict: no row scores it now.
    s.scores = common::scores();
    verdict(&mut s, "b").unwrap();
    let v = the(&s).verdict.clone().unwrap();
    let elo = 1200.0 + 32.0 * (0.0 - 1.0 / (1.0 + 10f64.powf(-200.0 / 400.0)));
    assert_eq!(v.a.before, at_start);
    assert!((v.a.after.elo - elo).abs() < 1e-9, "{}", v.a.after.elo);
    let opus = own(&s, OPUS);
    assert_eq!((opus.elo, opus.price, opus.matches), (v.a.after.elo, 0.25 * 1.0 + 0.75 * 2.0, 1));
}

#[test]
fn every_arena_command_is_the_operators_alone() {
    let mut s = to_judge(1000.0, 1);
    let seat = Sender::Agent("web-1/builder-1".into());
    let orchestrator = Sender::Orchestrator("web".into());
    for cmd in [
        json!({"arena": {}}),
        json!({"arena.start": {}}),
        json!({"arena.judge": {"match": "match-1", "cli": "codex", "model": "gpt-6.2-sol", "effort": "high"}}),
        json!({"arena.verdict": {"match": "match-1", "verdict": "a"}}),
        json!({"arena.cancel": {"match": "match-1"}}),
        json!({"arena.diff": {"match": "match-1", "side": "a"}}),
    ] {
        for from in [seat.clone(), orchestrator.clone()] {
            let e = s.cmd(from, cmd.clone()).unwrap_err();
            assert_eq!(e.code, ErrorCode::Buzz, "{cmd}");
        }
    }
    assert!(the(&s).judges.is_empty() && the(&s).verdict.is_none() && the(&s).cancelled_ms.is_none());
}

#[test]
fn own_rows_replace_their_shipped_rows_by_key_and_one_without_a_shipped_row_follows_them() {
    let shipped = sim(1500.0).scores;
    let key = pair(OPUS).key(Topic::Ui);
    let index = shipped.row(&key).unwrap().index;
    let row = |words: &str, elo: f64| Score::of(&pair(words).key(Topic::Ui), Standing { elo, price: 4.0, matches: 3 });
    let dropped = row("claude claude-sonnet-5-5 high", 1900.0);
    let laid: Scores = shipped.overlay([&row(OPUS, 1600.0), &dropped]);
    let r = laid.row(&key).unwrap();
    assert_eq!((r.elo, r.price, r.matches, r.shipped, r.index), (1600.0, 4.0, 3, Some(1500.0), index));
    let kept = laid.row(&dropped.key()).unwrap();
    let last = shipped.rows("builder", Some(Topic::Ui)).map(|(_, r)| r.index).max().unwrap();
    assert_eq!((kept.elo, kept.price, kept.matches, kept.shipped), (1900.0, 4.0, 3, None));
    assert!(kept.index > last, "{} after {last}", kept.index);
    let sol = laid.row(&pair(SOL).key(Topic::Ui)).unwrap();
    assert_eq!((sol.elo, sol.matches, sol.shipped), (1000.0, 0, Some(1000.0)));
    assert_eq!(laid.rows("builder", Some(Topic::Ui)).count(), shipped.rows("builder", Some(Topic::Ui)).count() + 1);
    assert_eq!(row(OPUS, 1.0).id(), "builder.ui claude claude-opus-5-5 high");
}

#[test]
fn an_own_row_without_a_shipped_row_still_routes_unless_the_catalog_dropped_its_model() {
    let mut s = Sim::new();
    s.through_brief("web-1", "web");
    let mut builder = s.state.agents["web-1/builder-1"].clone();
    builder.difficulty = Some(Difficulty::parse("ui=3.5").unwrap());
    let own = |words: &str| Score::of(&pair(words).key(Topic::Ui), Standing { elo: 5000.0, price: 0.1, matches: 4 });
    let shipped = s.scores.clone();
    let chosen = |s: &Sim| choice::choose(&s.state, s.ctx(), &builder, Why::Start, None).unwrap().choice.model;
    s.scores = shipped.overlay([&own("codex gpt-6.2-astra xhigh")]);
    assert_eq!(chosen(&s), "gpt-6.2-astra");
    s.scores = shipped.overlay([&own("codex gpt-5-retired xhigh")]);
    assert_eq!(chosen(&s), "gpt-6.2-sol");
}

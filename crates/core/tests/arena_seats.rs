// fac-836: an Arena match's seats in memory: its sides seated on their pairs with the task's request, their clones,
// installs and captures, the judges' votes, what a sealed seat may send, and the seats leaving when the match ends.

// why: test code: a failed unwrap is the test failing.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use common::Sim;
use mork_core::arena::Step;
use mork_core::decide::{Event, Intent, JobEnd, SessionSeen};
use mork_types::arena::{Checks, End, Judging, Pair, SideName, Submission, Suite, Task, Vote};
use mork_types::choice::{Rating, Topic};
use mork_types::config::{SeatOverride, Wall};
use mork_types::protocol::ErrorCode;
use mork_types::reply::Role;
use mork_types::state::{MessageKind, Sender};
use mork_types::usage::Stance;
use mork_types::work::{ArenaWork, Purpose};
use mork_types::{AgentKey, JobId, ProjectId};
use serde_json::{Value, json};

const SOL: &str = "codex gpt-6.2-sol xhigh";
const OPUS: &str = "claude claude-opus-5-5 high";
const REQUEST: &str = "Build the deliverable \"Project filter\" of this card, alone, in your clone.";
const A: &str = "arena/match-1/a";
const B: &str = "arena/match-1/b";
const JUDGE: &str = "arena/match-1/judge-1";

fn pair(words: &str) -> Pair {
    Pair::parse(words).unwrap()
}

fn sim() -> Sim {
    let mut s = Sim::new();
    let opus = json!({"seat": "builder.ui", "cli": "claude", "model": "claude-opus-5-5", "effort": "high",
                      "elo": 1000, "price": 2});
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

// match-1, Opus as side A and Sol as side B.
fn started() -> Sim {
    let mut s = sim();
    let step = Step::Start { task: task(), a: pair(OPUS), b: pair(SOL), request: REQUEST.into() };
    s.apply(Event::Arena(Box::new(step))).answer.unwrap().unwrap();
    s
}

fn side_work(side: SideName, pick: fn(&ArenaWork) -> bool) -> impl Fn(&Purpose) -> bool {
    move |p| matches!(p, Purpose::Arena { id, side: s, work } if id == "match-1" && *s == side && pick(work))
}

fn clone(w: &ArenaWork) -> bool {
    matches!(w, ArenaWork::Clone)
}

fn install(w: &ArenaWork) -> bool {
    matches!(w, ArenaWork::Install)
}

fn capture(w: &ArenaWork) -> bool {
    matches!(w, ArenaWork::Capture { .. })
}

// Both sides' clones made, with no install, so both turns are due.
fn cloned() -> Sim {
    let mut s = started();
    for side in SideName::BOTH {
        s.answer_job("clone", side_work(side, clone), json!({}));
    }
    s
}

fn fail(s: &mut Sim, id: &JobId, words: &str) {
    s.apply(Event::JobRunning { id: id.clone() });
    s.apply(Event::JobEnded { id: id.clone(), end: JobEnd::Failed { words: words.into() } });
}

fn cut(s: &mut Sim, id: JobId) {
    s.apply(Event::JobRunning { id: id.clone() });
    s.apply(Event::JobEnded { id, end: JobEnd::Cut { session: SessionSeen::default() } });
}

fn reply(outcome: &str, message: &str) -> Value {
    json!({
        "hand": {"color": "grey", "headline": "Done", "message": message, "ask": false},
        "messages": [], "findings": [], "risks": [], "outcome": outcome,
        "schema": mork_types::reply::SCHEMA_VERSION
    })
}

fn built(head: &str) -> Submission {
    let head = Some(head.to_owned());
    Submission {
        end: End::Built,
        head,
        files: 2,
        added: 30,
        removed: 4,
        cost_micros: 1_500_000,
        cost_unknown: false,
        ms: 9,
    }
}

fn agent(s: &Sim, key: &str) -> Option<mork_types::state::Agent> {
    s.state.agents.get(&AgentKey::new(key)).cloned()
}

// Both sides submitted, checked and tested, then a judge invited on Opus.
fn judged() -> Sim {
    let mut s = cloned();
    for (side, head) in [(SideName::A, "headA"), (SideName::B, "headB")] {
        let id = || "match-1".to_owned();
        s.apply(Event::Arena(Box::new(Step::Submitted { id: id(), side, submission: built(head) })));
        let checks = Checks::Ran { passed: true, findings: Vec::new() };
        s.apply(Event::Arena(Box::new(Step::Checked { id: id(), side, checks })));
        let suite =
            Suite::Ran { passed: false, failures: vec!["usage::filters".into()], tail: Vec::new(), tests: Some(3) };
        s.apply(Event::Arena(Box::new(Step::Tested { id: id(), side, suite })));
    }
    let invite =
        json!({"arena.judge": {"match": "match-1", "cli": "claude", "model": "claude-opus-5-5", "effort": "xhigh"}});
    s.operator(invite).unwrap();
    s
}

#[test]
fn a_start_seats_both_sides_on_their_pairs_with_the_request_and_holds_their_turns_for_their_clones() {
    let mut s = started();
    for (key, words) in [(A, OPUS), (B, SOL)] {
        let a = agent(&s, key).unwrap();
        let choice = a.choice.clone().unwrap();
        assert_eq!((a.role, a.seat.as_str(), a.place.as_str()), (Role::Side, "builder", key));
        assert_eq!(
            (pair(&format!("{} {} {}", choice.cli.as_str(), choice.model, choice.effort.as_str())), choice.by.as_str()),
            (pair(words), "arena")
        );
        let asked: Vec<_> = s.messages(key).into_iter().filter(|m| m.from == Sender::Engine).collect();
        assert_eq!((asked.len(), asked[0].kind, asked[0].text.as_str()), (1, MessageKind::Request, REQUEST));
        assert!(!s.owed(key), "{key} waits for its clone");
    }
    assert_eq!(s.open_jobs(|p| matches!(p, Purpose::Arena { work: ArenaWork::Clone, .. })).len(), 2);
    s.answer_job("clone", side_work(SideName::A, clone), json!({}));
    assert!(s.owed(A) && !s.owed(B), "with no install, a side's turn is due once its own clone is made");

    let mut s = started();
    s.config.projects.get_mut(&ProjectId::new("web")).unwrap().install = Some("npm ci".into());
    s.answer_job("clone", side_work(SideName::A, clone), json!({}));
    assert!(!s.owed(A), "its install is still to run");
    s.answer_job("install", side_work(SideName::A, install), json!({}));
    assert!(s.owed(A));
}

#[test]
fn a_side_runs_walled_on_the_builder_seats_settings_and_its_prompt_lists_no_memory_and_nobody_to_ask() {
    let mut s = cloned();
    s.config.seats.insert("builder".into(), SeatOverride { wall: Some(Wall::None), ..SeatOverride::default() });
    let side = agent(&s, A).unwrap();
    let seat = mork_core::agents::models::seat(&s.config, &side).unwrap();
    assert_eq!((seat.name.as_str(), seat.wall), ("builder", Wall::Full));
    let (_, prompt) = s.turn_started_with_argv(A, &["x"]);
    assert!(prompt.contains("nobody answers you"), "{prompt}");
    assert!(prompt.contains(REQUEST), "{prompt}");
    assert!(!prompt.contains("Lessons other agents left"), "{prompt}");
}

#[test]
fn a_sides_first_ended_turn_captures_its_head_and_the_capture_is_its_submission() {
    let mut s = cloned();
    s.turn(A, reply("built", "Built and committed."));
    let job = s.open_jobs(side_work(SideName::A, capture));
    assert_eq!(
        s.purpose(&job[0]),
        Purpose::Arena { id: "match-1".into(), side: SideName::A, work: ArenaWork::Capture { end: End::Built } }
    );
    assert!(!s.owed(A), "nobody answers a side: no turn follows its end");
    s.end_job(&job[0], serde_json::to_value(built("headA")).unwrap());
    assert_eq!(s.state.matches["match-1"].a.submission, Some(built("headA")));

    s.turn(B, reply("blocked", "The filter needs an API the card doesn't have."));
    let job = s.open_jobs(side_work(SideName::B, capture));
    assert_eq!(
        s.purpose(&job[0]),
        Purpose::Arena { id: "match-1".into(), side: SideName::B, work: ArenaWork::Capture { end: End::Blocked } }
    );
    fail(&mut s, &job[0], "the clone has no status.json");
    let b = s.state.matches["match-1"].b.submission.clone().unwrap();
    assert_eq!((b.end, b.head, b.cost_unknown), (End::Blocked, None, true), "an uncaptured head is nothing committed");
}

#[test]
fn a_side_whose_clone_fails_ends_failed_with_nothing_committed() {
    let mut s = started();
    let job = s.open_jobs(side_work(SideName::B, clone));
    fail(&mut s, &job[0], "the mirror holds no start1");
    assert!(agent(&s, B).is_none());
    let b = s.state.matches["match-1"].b.submission.clone().unwrap();
    assert_eq!((b.end, b.head), (End::Failed, None));
    assert!(
        s.journal.iter().any(|(_, kind, _, row)| kind == "arena.unmade" && row["why"] == "the mirror holds no start1")
    );
}

#[test]
fn a_judge_is_seated_on_the_reviewer_seat_with_both_sides_results_and_votes_with_its_reason() {
    let mut s = judged();
    let j = agent(&s, JUDGE).unwrap();
    assert_eq!((j.role, j.seat.as_str()), (Role::Judge, "reviewer"));
    assert!(s.owed(JUDGE), "a judge needs no clone of its own");
    let request = s.messages(JUDGE).into_iter().find(|m| m.from == Sender::Engine).unwrap().text;
    for words in ["side A's is `a/`", "head headA", "head headB", "Suite: failed.\n- usage::filters", REQUEST] {
        assert!(request.contains(words), "{words}: {request}");
    }
    s.turn(JUDGE, reply("vote-b", "B keeps the address bar in step."));
    let vote = Judging::Voted { vote: Vote::B, reason: "B keeps the address bar in step.".into() };
    assert_eq!(s.state.matches["match-1"].judges[0].state, vote);
    assert!(!s.owed(JUDGE));
}

#[test]
fn a_sealed_seat_sends_only_test_runs_in_its_own_clone() {
    let mut s = judged();
    for key in [A, JUDGE] {
        let from = Sender::Agent(AgentKey::new(key));
        for cmd in [
            json!({"say": {"place": key, "kind": "request", "text": "Is the filter per project?"}}),
            json!({"test.lease": {"kind": "checks", "command": []}}),
            json!({"test.lease": {"kind": "walls", "command": ["t1_walls"]}}),
            json!({"arena.cancel": {"match": "match-1"}}),
            json!({"memory.search": {"words": "filter"}}),
        ] {
            let e = s.cmd(from.clone(), cmd.clone()).unwrap_err();
            assert_eq!(e.code, ErrorCode::Buzz, "{key} {cmd}: {}", e.message);
        }
    }
    let run = json!({"test.lease": {"kind": "run", "command": ["npm", "test"]}});
    let side = s.cmd(Sender::Agent(AgentKey::new(A)), run.clone());
    assert!(side.as_ref().is_ok_and(|v| !v.is_null()), "{side:?}");
    let judge = s.cmd(Sender::Agent(AgentKey::new(JUDGE)), run).unwrap_err();
    assert_eq!(
        (judge.code, judge.message.as_str()),
        (ErrorCode::Refused, "no clone to test in"),
        "a judge writes neither side"
    );
}

#[test]
fn a_cancel_or_a_verdict_lets_the_matchs_seats_go_and_stops_their_work() {
    let mut s = started();
    let clones = s.open_jobs(|p| matches!(p, Purpose::Arena { work: ArenaWork::Clone, .. }));
    s.intents.clear();
    s.operator(json!({"arena.cancel": {"match": "match-1"}})).unwrap();
    assert!(agent(&s, A).is_none() && agent(&s, B).is_none());
    let stopped: Vec<JobId> = s
        .intents
        .iter()
        .filter_map(|i| match i {
            Intent::StopJob { id } => Some(id.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(stopped, clones);
    let end = JobEnd::Finished { reply: Ok(json!({})), session: SessionSeen::default() };
    s.apply(Event::JobRunning { id: clones[0].clone() });
    s.apply(Event::JobEnded { id: clones[0].clone(), end });
    assert!(s.state.matches["match-1"].a.submission.is_none(), "a cancelled match takes no more work");

    let mut s = judged();
    s.operator(json!({"arena.verdict": {"match": "match-1", "verdict": "a"}})).unwrap();
    assert!([A, B, JUDGE].iter().all(|k| agent(&s, k).is_none()));
}

#[test]
fn no_general_read_shows_a_match_place_or_tells_its_sides_spend_apart() {
    let s = started();
    for from in [Sender::Operator, Sender::Agent(AgentKey::new("web-1/foreman"))] {
        let e = mork_core::views::journal::reach(&s.state, &from, None, [A]).unwrap_err();
        assert!(e.contains("Arena match's place"), "{e}");
    }
    let cost =
        |agent: &str, delta: u64| json!({"agent": agent, "delta": delta, "cli": "codex", "model": "gpt-6.2-sol"});
    let rows = [cost(A, 1_000_000), cost(B, 3_000_000), cost(JUDGE, 500_000)];
    let rows: Vec<mork_core::views::burn::Row<'_>> = rows.iter().map(|r| (1, None, "cost", r)).collect();
    let none = std::collections::BTreeMap::new();
    let burn = mork_core::views::burn::recent(0, &rows, &[], &none, &std::collections::BTreeMap::new(), &[]);
    let roles: Vec<(&str, u64)> = burn.roles.iter().map(|r| (r.role.as_str(), r.cents)).collect();
    assert_eq!(roles, [("side", 400), ("judge", 50)], "a match's sides spend under one row");
}

#[test]
fn a_side_keeps_its_pair_and_waits_while_its_pool_is_skipped_not_only_once_reached() {
    let mut s = cloned();
    s.state.stances.get_mut("codex").unwrap().stance = Stance::Skip;
    assert!(s.owed(A) && !s.owed(B), "Sol's pool is skipped: side B waits on its pair");
    assert_eq!(agent(&s, B).unwrap().choice.unwrap().model, "gpt-6.2-sol");
    s.state.stances.get_mut("codex").unwrap().stance = Stance::Burn;
    assert!(s.owed(B), "its turn runs once its pool opens");
}

#[test]
fn a_judge_keeps_an_overrides_rule_and_waits_only_once_its_window_is_reached() {
    let mut s = judged();
    s.state.stances.get_mut("claude live").unwrap().stance = Stance::Skip;
    assert!(s.owed(JUDGE), "a skipped pool doesn't hold a judge the operator invited");
    let account = Some(mork_types::usage::Account { id: "live".into(), plan: "max".into() });
    let reached = mork_types::usage::Limit {
        cli: mork_types::config::Cli::Claude,
        account,
        bucket: "account".into(),
        window: "week".into(),
        percent: Some(100),
        resets_at: Some(s.now / 1000 + 3600),
        reached: true,
        seen_ms: s.now,
    };
    s.state.limits.insert(reached.key(), reached);
    assert!(!s.owed(JUDGE), "its reached window holds it until the reset");
    assert_eq!(agent(&s, JUDGE).unwrap().choice.unwrap().model, "claude-opus-5-5");
}

#[test]
fn a_second_cut_in_a_row_ends_a_side_failed_with_its_head_captured_and_a_judge_failed_raising_no_ask() {
    let mut s = cloned();
    let first = s.turn_started(A);
    cut(&mut s, first);
    assert!(s.owed(A), "a first cut runs once more");
    let second = s.turn_started(A);
    cut(&mut s, second);
    assert!(!s.owed(A) && s.state.asks.is_empty(), "{:?}", s.state.asks);
    let job = s.open_jobs(side_work(SideName::A, capture));
    assert_eq!(
        s.purpose(&job[0]),
        Purpose::Arena { id: "match-1".into(), side: SideName::A, work: ArenaWork::Capture { end: End::Failed } }
    );

    let mut s = judged();
    for _ in 0..2 {
        let id = s.turn_started(JUDGE);
        cut(&mut s, id);
    }
    let failed = Judging::Failed { why: "its turn was cut twice in a row".into() };
    assert_eq!(s.state.matches["match-1"].judges[0].state, failed);
    assert!(!s.owed(JUDGE) && s.state.asks.is_empty(), "{:?}", s.state.asks);
}

#[test]
fn a_cut_capture_runs_once_more_and_a_second_cut_in_a_row_captures_nothing() {
    let mut s = cloned();
    s.turn(A, reply("built", "Built and committed."));
    let first = s.open_jobs(side_work(SideName::A, capture));
    cut(&mut s, first[0].clone());
    let again = s.open_jobs(side_work(SideName::A, capture));
    assert_eq!(again.len(), 1, "a cut capture runs once more");
    assert!(again[0] != first[0] && s.state.matches["match-1"].a.cut);
    s.end_job(&again[0], serde_json::to_value(built("headA")).unwrap());
    let a = &s.state.matches["match-1"].a;
    assert_eq!((a.submission.clone(), a.cut), (Some(built("headA")), false));

    let mut s = cloned();
    s.turn(A, reply("built", "Built and committed."));
    for _ in 0..2 {
        let id = s.open_jobs(side_work(SideName::A, capture))[0].clone();
        cut(&mut s, id);
    }
    let a = &s.state.matches["match-1"].a;
    let got = a.submission.as_ref().map(|x| (x.end, x.head.clone()));
    assert_eq!((got, a.cut), (Some((End::Built, None)), false), "a second cut in a row is nothing captured");
    assert!(s.open_jobs(side_work(SideName::A, capture)).is_empty());
}

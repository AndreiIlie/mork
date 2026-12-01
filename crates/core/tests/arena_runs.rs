// fac-836: an Arena side's checks and suite in memory: its runs' clone, the walled run, Mork's wall tests after, a
// card's waiting run first, a cut job once more, and what couldn't run said so.

// why: test code: a failed unwrap is the test failing.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use common::Sim;
use mork_core::arena::Step;
use mork_core::decide::{Event, JobEnd, SessionSeen};
use mork_types::arena::{CheckFinding, Checks, End, Pair, SideName, Status, Submission, Suite, Task};
use mork_types::choice::{Rating, Topic};
use mork_types::state::Sender;
use mork_types::work::{ArenaRun, ArenaWork, CheckRun, Checkout, FinalRun, Purpose};
use mork_types::{AgentKey, JobId, ProjectId, Sha};
use serde_json::{Value, json};

const A: &str = "arena/match-1/a";
const B: &str = "arena/match-1/b";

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
        card: "web-9".into(),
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

// match-1 started, both sides' clones made, so both turns are due.
fn started(s: &mut Sim) {
    let pairs = [Pair::parse("claude claude-opus-5-5 high").unwrap(), Pair::parse("codex gpt-6.2-sol xhigh").unwrap()];
    let [a, b] = pairs;
    let step = Step::Start { task: task(), a, b, request: "Build it.".into() };
    s.apply(Event::Arena(Box::new(step))).answer.unwrap().unwrap();
    for side in SideName::BOTH {
        s.answer_job("clone", work_of(side, |w| *w == ArenaWork::Clone), json!({}));
    }
}

fn work_of(side: SideName, pick: impl Fn(&ArenaWork) -> bool) -> impl Fn(&Purpose) -> bool {
    move |p| matches!(p, Purpose::Arena { id, side: s, work } if id == "match-1" && *s == side && pick(work))
}

fn reply(outcome: &str) -> Value {
    json!({
        "hand": {"color": "grey", "headline": "Done", "message": "Done.", "ask": false},
        "messages": [], "findings": [], "risks": [], "outcome": outcome,
        "schema": mork_types::reply::SCHEMA_VERSION
    })
}

fn submission(head: Option<&str>) -> Submission {
    Submission {
        end: End::Built,
        head: head.map(str::to_owned),
        files: 1,
        added: 3,
        removed: 1,
        cost_micros: 1,
        cost_unknown: false,
        ms: 1,
    }
}

// A side's turn ends `built`, its head captured as `head`.
fn submit(s: &mut Sim, side: SideName, key: &str, head: Option<&str>) {
    s.turn(key, reply("built"));
    let capture = work_of(side, |w| matches!(w, ArenaWork::Capture { .. }));
    s.answer_job("capture", capture, serde_json::to_value(submission(head)).unwrap());
}

fn checkout(head: &str) -> Checkout {
    Checkout { head: Some(Sha::new(head)), tree: Some("t1".into()), tracked_clean: true, clean: true }
}

fn checks_run(head: &str, exit: i32, findings: &[Value]) -> CheckRun {
    CheckRun {
        head: Sha::new(head),
        exit: Some(exit),
        report: Some(json!({"status": exit, "findings": findings})),
        failure_output: None,
        folder_commit: "c1".into(),
        folder_dirty: false,
        located: Vec::new(),
        folder_moved: false,
    }
}

// A run on `head`: its checks, when it ran them, and its suite's exit, rows, last lines and count.
fn ran(head: &str, checks: Option<CheckRun>, exit: Option<i32>, failures: &[&str], tests: Option<u64>) -> Value {
    let run = FinalRun {
        head: Sha::new(head),
        before: checkout(head),
        after: checkout(head),
        checks,
        ran: true,
        exit,
        output: "the last lines".into(),
        phase: None,
        failing: None,
        logs: std::collections::BTreeMap::new(),
    };
    let failures = failures.iter().map(|f| (*f).to_owned()).collect();
    serde_json::to_value(ArenaRun { run, failures, tail: Vec::new(), tests }).unwrap()
}

fn run_jobs(s: &mut Sim, side: SideName) -> Vec<JobId> {
    s.open_jobs(work_of(side, |w| *w == ArenaWork::Run))
}

fn side(s: &Sim, side: SideName) -> mork_types::arena::Side {
    s.state.matches["match-1"].side(side).clone()
}

// Whether the engine's lease for a side's runs is held.
fn held(s: &Sim, side: &str) -> bool {
    s.state.leases.contains_key(format!("engine-arena/match-1/{side}").as_str())
}

// Side A submitted on `headA` and its runs' clone made: its walled run is next.
fn cloned_run(s: &mut Sim) {
    started(s);
    submit(s, SideName::A, A, Some("headA"));
    s.answer_job("run clone", work_of(SideName::A, |w| *w == ArenaWork::RunClone), json!({}));
}

#[test]
fn a_submitted_head_runs_its_checks_then_its_suite_in_a_fresh_clone_under_a_slot_freed_as_it_ends() {
    let mut s = sim();
    started(&mut s);
    submit(&mut s, SideName::A, A, Some("headA"));
    assert_eq!(s.open_jobs(work_of(SideName::A, |w| *w == ArenaWork::RunClone)).len(), 1);
    assert!(!held(&s, "a"), "making the runs' clone takes no slot");
    s.answer_job("run clone", work_of(SideName::A, |w| *w == ArenaWork::RunClone), json!({}));
    assert!(held(&s, "a") && run_jobs(&mut s, SideName::A).len() == 1);

    let finding = json!({"file": "web/src/Usage.tsx", "line": 212, "summary": "TS2345: not assignable"});
    let checks = checks_run("headA", 1, std::slice::from_ref(&finding));
    let failed = ["web/src/Usage.test.ts · filters by project"];
    s.answer_job(
        "run",
        work_of(SideName::A, |w| *w == ArenaWork::Run),
        ran("headA", Some(checks), Some(1), &failed, None),
    );
    let a = side(&s, SideName::A);
    let finding = CheckFinding { at: "web/src/Usage.tsx:212".into(), words: "TS2345: not assignable".into() };
    assert_eq!(a.checks, Some(Checks::Ran { passed: false, findings: vec![finding] }));
    let suite = Suite::Ran { passed: false, failures: vec![failed[0].into()], tail: Vec::new(), tests: None };
    assert_eq!(a.suite, Some(suite), "the suite runs whatever the checks found");
    assert!(!held(&s, "a"), "its slot goes with its run");
    assert_eq!(s.state.matches["match-1"].status(), Status::Building);

    submit(&mut s, SideName::B, B, None);
    assert!(s.open_jobs(work_of(SideName::B, |_| true)).is_empty(), "nothing committed runs nothing");
    assert_eq!(s.state.matches["match-1"].status(), Status::ToJudge);
}

#[test]
fn a_cards_waiting_run_takes_a_free_slot_before_a_sides_run() {
    let mut s = sim();
    s.through_brief("web-1", "web");
    let builder = Sender::Agent(AgentKey::new("web-1/builder-1"));
    let lease = s.cmd(builder.clone(), json!({"test.lease": {"kind": "run", "command": ["npm", "test"]}})).unwrap();
    s.built("web-1", "h1", "base1");
    assert!(s.card("web-1").gates.slot_wait.is_some(), "its builder's run holds the card's slot");

    cloned_run(&mut s);
    assert!(run_jobs(&mut s, SideName::A).is_empty(), "a slot is free, but the card's run waits for one");
    assert_eq!(side(&s, SideName::A).waiting, Some(ArenaWork::Run));

    let id = lease["lease"]["id"].as_str().unwrap();
    s.cmd(builder, json!({"test.done": {"lease": id, "exit": 0}})).unwrap();
    assert!(s.card("web-1").gates.slot_wait.is_none(), "the card's checks went first");
    assert_eq!((side(&s, SideName::A).waiting, run_jobs(&mut s, SideName::A).len()), (None, 1));
}

#[test]
fn a_sides_run_waits_while_its_projects_slots_are_taken_and_starts_on_a_tick_once_one_frees() {
    let mut s = sim();
    s.config.projects.get_mut(&ProjectId::new("web")).unwrap().slots = 0;
    cloned_run(&mut s);
    assert_eq!(side(&s, SideName::A).waiting, Some(ArenaWork::Run));
    assert!(run_jobs(&mut s, SideName::A).is_empty());
    s.config.projects.get_mut(&ProjectId::new("web")).unwrap().slots = 2;
    s.apply(Event::Tick);
    assert_eq!((side(&s, SideName::A).waiting, run_jobs(&mut s, SideName::A).len()), (None, 1));
}

#[test]
fn a_cut_run_runs_once_more_and_a_second_cut_is_why_neither_section_ran() {
    let mut s = sim();
    cloned_run(&mut s);
    let cut = |s: &mut Sim| {
        let id = run_jobs(s, SideName::A)[0].clone();
        s.apply(Event::JobRunning { id: id.clone() });
        s.apply(Event::JobEnded { id, end: JobEnd::Cut { session: SessionSeen::default() } });
    };
    cut(&mut s);
    assert_eq!(run_jobs(&mut s, SideName::A).len(), 1, "a cut run runs once more");
    assert!(side(&s, SideName::A).cut);
    cut(&mut s);
    let a = side(&s, SideName::A);
    let why = "it was cut twice in a row".to_owned();
    assert_eq!((a.checks, a.suite), (Some(Checks::Unrun { why: why.clone() }), Some(Suite::Unrun { why })));
    assert!(!a.cut && run_jobs(&mut s, SideName::A).is_empty());
}

#[test]
fn a_run_without_a_result_or_that_couldnt_run_says_why_with_no_ask() {
    let mut s = sim();
    cloned_run(&mut s);
    let id = run_jobs(&mut s, SideName::A)[0].clone();
    s.apply(Event::JobRunning { id: id.clone() });
    s.apply(Event::JobEnded { id, end: JobEnd::Failed { words: "it wrote no final.json\nmore".into() } });
    let a = side(&s, SideName::A);
    let why = "it wrote no final.json".to_owned();
    assert_eq!((a.checks, a.suite), (Some(Checks::Unrun { why: why.clone() }), Some(Suite::Unrun { why })));
    assert!(s.state.asks.is_empty(), "a match raises no ask");

    let mut s = sim();
    cloned_run(&mut s);
    let mut dirty = checks_run("headA", 0, &[]);
    dirty.folder_dirty = true;
    s.answer_job(
        "run",
        work_of(SideName::A, |w| *w == ArenaWork::Run),
        ran("headA", Some(dirty), Some(127), &[], None),
    );
    let a = side(&s, SideName::A);
    let checks = Checks::Unrun { why: "they can't be trusted: the checks folder has uncommitted changes".into() };
    assert_eq!(a.checks, Some(checks));
    assert!(
        matches!(&a.suite, Some(Suite::Unrun { why }) if why.starts_with("the suite couldn't run (exit 127)")),
        "{:?}",
        a.suite
    );
}

#[test]
fn morks_own_walled_suite_that_passed_owes_its_wall_tests_outside_every_wall_with_its_count_kept() {
    let mut s = sim();
    s.config.mork.project = Some(ProjectId::new("web"));
    cloned_run(&mut s);
    let passed = ran("headA", Some(checks_run("headA", 0, &[])), Some(0), &[], Some(1284));
    s.answer_job("run", work_of(SideName::A, |w| *w == ArenaWork::Run), passed);
    let a = side(&s, SideName::A);
    assert_eq!((a.checks, a.suite), (Some(Checks::Ran { passed: true, findings: Vec::new() }), None));
    let walls = |w: &ArenaWork| *w == ArenaWork::Walls { tests: Some(1284) };
    assert_eq!(s.open_jobs(work_of(SideName::A, walls)).len(), 1);
    assert!(held(&s, "a"));

    let failed = ["crates/app/tests/t1_walls.rs · a_side_sees_no_clone"];
    s.answer_job("walls", work_of(SideName::A, walls), ran("headA", None, Some(101), &failed, Some(3)));
    let suite = Suite::Ran { passed: false, failures: vec![failed[0].into()], tail: Vec::new(), tests: Some(1284) };
    assert_eq!(side(&s, SideName::A).suite, Some(suite), "the walled run's count is the suite's");
    assert!(!held(&s, "a"));
}

#[test]
fn a_cancel_frees_a_slot_no_job_holds_yet_and_starts_no_waiting_run_of_its_own() {
    let mut s = sim();
    s.config.projects.get_mut(&ProjectId::new("web")).unwrap().slots = 1;
    started(&mut s);
    submit(&mut s, SideName::A, A, Some("headA"));
    submit(&mut s, SideName::B, B, Some("headB"));
    let clones = s.open_jobs(|p| matches!(p, Purpose::Arena { work: ArenaWork::RunClone, .. }));
    // Ended one by one, so side B's run stays owed and unrecorded: no job holds its slot yet.
    for id in clones.iter().rev() {
        s.end_job(id, json!({}));
    }
    assert_eq!(side(&s, SideName::A).waiting, Some(ArenaWork::Run), "side B's run holds the one slot");
    assert!(held(&s, "b"));
    s.operator(json!({"arena.cancel": {"match": "match-1"}})).unwrap();
    assert!(!held(&s, "b") && !held(&s, "a"), "the slot it freed went to no run of its own");
    assert!(s.state.owed_work.values().all(|p| !matches!(p, Purpose::Arena { .. })));
    assert_eq!(side(&s, SideName::B).checks, None, "a cancelled match takes no more results");
}

// fac-836: an Arena side's checks and suite in memory: its runs' clone, the walled run, Mork's wall tests after, a
// card's waiting run first, a cut job once more from a fresh clone, and what couldn't run said so.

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
    serde_json::to_value(ArenaRun { run, failures, tail: Vec::new(), tests, install_failed: false }).unwrap()
}

// A run whose suite ran in its walled phase, its wall tests skipped and recorded.
fn walled(mut run: Value) -> Value {
    run["run"]["phase"] = json!("walled");
    run
}

// A side's walled run, owed with the project's suite command.
fn run_work() -> ArenaWork {
    ArenaWork::Run { test: Some("npm test".into()) }
}

fn is_run(w: &ArenaWork) -> bool {
    matches!(w, ArenaWork::Run { .. })
}

fn run_jobs(s: &mut Sim, side: SideName) -> Vec<JobId> {
    s.open_jobs(work_of(side, is_run))
}

fn clone_jobs(s: &mut Sim, side: SideName) -> Vec<JobId> {
    s.open_jobs(work_of(side, |w| matches!(w, ArenaWork::RunClone { .. })))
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
    s.answer_job("run clone", work_of(SideName::A, |w| matches!(w, ArenaWork::RunClone { .. })), json!({}));
}

#[test]
fn a_submitted_head_runs_its_checks_then_its_suite_in_a_fresh_clone_under_a_slot_freed_as_it_ends() {
    let mut s = sim();
    started(&mut s);
    submit(&mut s, SideName::A, A, Some("headA"));
    assert_eq!(s.open_jobs(work_of(SideName::A, |w| matches!(w, ArenaWork::RunClone { .. }))).len(), 1);
    assert!(!held(&s, "a"), "making the runs' clone takes no slot");
    s.answer_job("run clone", work_of(SideName::A, |w| matches!(w, ArenaWork::RunClone { .. })), json!({}));
    assert!(held(&s, "a") && run_jobs(&mut s, SideName::A).len() == 1);

    let finding = json!({"file": "web/src/Usage.tsx", "line": 212, "summary": "TS2345: not assignable"});
    let checks = checks_run("headA", 1, std::slice::from_ref(&finding));
    let failed = ["web/src/Usage.test.ts · filters by project"];
    s.answer_job("run", work_of(SideName::A, is_run), ran("headA", Some(checks), Some(1), &failed, None));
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
    assert_eq!(side(&s, SideName::A).waiting, Some(run_work()));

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
    assert_eq!(side(&s, SideName::A).waiting, Some(run_work()));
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
    assert!(run_jobs(&mut s, SideName::A).is_empty(), "what the cut run left in its clone can't hold its retry");
    assert_eq!(clone_jobs(&mut s, SideName::A).len(), 1, "a cut run runs once more, from a fresh clone");
    s.answer_job("run clone", work_of(SideName::A, |w| matches!(w, ArenaWork::RunClone { .. })), json!({}));
    assert!(side(&s, SideName::A).cut, "the fresh clone's making keeps the mark");
    assert_eq!(run_jobs(&mut s, SideName::A).len(), 1);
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
    s.answer_job("run", work_of(SideName::A, is_run), ran("headA", Some(dirty), Some(127), &[], None));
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
    let passed = walled(ran("headA", Some(checks_run("headA", 0, &[])), Some(0), &[], Some(1284)));
    s.answer_job("run", work_of(SideName::A, is_run), passed);
    let a = side(&s, SideName::A);
    assert_eq!((a.checks, a.suite), (Some(Checks::Ran { passed: true, findings: Vec::new() }), None));
    let walls = |w: &ArenaWork| *w == ArenaWork::Walls { test: "npm test".into(), tests: Some(1284) };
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
    let clones = s.open_jobs(|p| matches!(p, Purpose::Arena { work: ArenaWork::RunClone { .. }, .. }));
    // Ended one by one, so side B's run stays owed and unrecorded: no job holds its slot yet.
    for id in clones.iter().rev() {
        s.end_job(id, json!({}));
    }
    assert_eq!(side(&s, SideName::A).waiting, Some(run_work()), "side B's run holds the one slot");
    assert!(held(&s, "b"));
    s.operator(json!({"arena.cancel": {"match": "match-1"}})).unwrap();
    assert!(!held(&s, "b") && !held(&s, "a"), "the slot it freed went to no run of its own");
    assert!(s.state.owed_work.values().all(|p| !matches!(p, Purpose::Arena { .. })));
    assert_eq!(side(&s, SideName::B).checks, None, "a cancelled match takes no more results");
}

#[test]
fn a_card_of_another_project_held_back_by_the_machines_runs_alone_takes_a_freed_machine_slot_first() {
    let mut s = sim();
    s.config.mork.max_test_runs = 1;
    s.config.projects.insert("other".into(), s.config.projects["web"].clone());
    s.through_brief("web-1", "web");
    s.through_brief("other-1", "other");
    let builder = Sender::Agent(AgentKey::new("web-1/builder-1"));
    s.cmd(builder, json!({"test.lease": {"kind": "run", "command": ["npm", "test"]}})).unwrap();
    s.built("other-1", "h1", "base1");
    assert!(s.card("other-1").gates.slot_wait.is_some(), "the builder's run holds the machine's one slot");

    started(&mut s);
    submit(&mut s, SideName::A, A, Some("headA"));
    s.config.mork.max_test_runs = 2;
    s.answer_job("run clone", work_of(SideName::A, |w| matches!(w, ArenaWork::RunClone { .. })), json!({}));
    assert!(run_jobs(&mut s, SideName::A).is_empty(), "the machine's new slot is the waiting card's");
    s.apply(Event::Tick);
    assert!(s.card("other-1").gates.slot_wait.is_none(), "the card's checks took it");
    assert_eq!(side(&s, SideName::A).waiting, Some(run_work()));
}

#[test]
fn a_cards_run_waiting_on_its_own_projects_slots_leaves_the_machines_free_slot_to_a_side() {
    let mut s = sim();
    s.config.projects.insert("other".into(), s.config.projects["web"].clone());
    s.config.projects.get_mut(&ProjectId::new("other")).unwrap().slots = 0;
    s.through_brief("other-1", "other");
    s.built("other-1", "h1", "base1");
    assert!(s.card("other-1").gates.slot_wait.is_some(), "its project has no slot");
    cloned_run(&mut s);
    assert_eq!(run_jobs(&mut s, SideName::A).len(), 1, "no slot of its run's would go to the card");
}

#[test]
fn a_run_launched_on_a_dirty_checks_folder_ran_nothing_and_says_so() {
    let mut s = sim();
    cloned_run(&mut s);
    let none = Checkout { head: None, tree: None, tracked_clean: false, clean: false };
    let mut checks = checks_run("headA", 0, &[]);
    (checks.exit, checks.report, checks.folder_dirty) = (None, None, true);
    let run = FinalRun {
        head: Sha::new("headA"),
        before: none.clone(),
        after: none,
        checks: Some(checks),
        ran: false,
        exit: None,
        output: String::new(),
        phase: None,
        failing: None,
        logs: std::collections::BTreeMap::new(),
    };
    let r = ArenaRun { run, failures: Vec::new(), tail: Vec::new(), tests: None, install_failed: false };
    s.answer_job("run", work_of(SideName::A, is_run), serde_json::to_value(r).unwrap());
    let a = side(&s, SideName::A);
    let why = "nothing ran, as its checks can't be trusted: the checks folder has uncommitted changes".to_owned();
    assert_eq!((a.checks, a.suite), (Some(Checks::Unrun { why: why.clone() }), Some(Suite::Unrun { why })));
}

#[test]
fn a_failed_install_is_why_neither_section_ran_never_a_failed_suite() {
    let mut s = sim();
    cloned_run(&mut s);
    let mut v = ran("headA", None, Some(1), &[], None);
    (v["run"]["output"], v["install_failed"]) = (json!("npm ERR! missing script\nnpm ERR! exit 1"), json!(true));
    s.answer_job("run", work_of(SideName::A, is_run), v);
    let a = side(&s, SideName::A);
    let why = "the install failed (exit 1): npm ERR! missing script / npm ERR! exit 1".to_owned();
    assert_eq!((a.checks, a.suite), (Some(Checks::Unrun { why: why.clone() }), Some(Suite::Unrun { why })));
}

#[test]
fn morks_wall_tests_run_the_command_their_walled_run_was_owed_whatever_a_reload_set_since() {
    let mut s = sim();
    s.config.mork.project = Some(ProjectId::new("web"));
    cloned_run(&mut s);
    assert_eq!(s.open_jobs(work_of(SideName::A, |w| *w == run_work())).len(), 1, "owed with the suite's command");
    s.config.projects.get_mut(&ProjectId::new("web")).unwrap().test = "npm run other".into();
    let passed = ran("headA", Some(checks_run("headA", 0, &[])), Some(0), &[], Some(9));
    s.answer_job("run", work_of(SideName::A, is_run), walled(passed));
    let walls = |w: &ArenaWork| *w == ArenaWork::Walls { test: "npm test".into(), tests: Some(9) };
    assert_eq!(s.open_jobs(work_of(SideName::A, walls)).len(), 1);
}

#[test]
fn morks_wall_tests_cut_run_again_from_a_fresh_clone_and_a_second_cut_ends_them() {
    let mut s = sim();
    s.config.mork.project = Some(ProjectId::new("web"));
    cloned_run(&mut s);
    let walls = |w: &ArenaWork| matches!(w, ArenaWork::Walls { .. });
    let pass_and_cut = |s: &mut Sim| {
        let passed = ran("headA", Some(checks_run("headA", 0, &[])), Some(0), &[], Some(9));
        s.answer_job("run", work_of(SideName::A, is_run), walled(passed));
        let id = s.open_jobs(work_of(SideName::A, walls))[0].clone();
        s.apply(Event::JobRunning { id: id.clone() });
        s.apply(Event::JobEnded { id, end: JobEnd::Cut { session: SessionSeen::default() } });
    };
    pass_and_cut(&mut s);
    assert_eq!(clone_jobs(&mut s, SideName::A).len(), 1, "its install is in no fresh clone: the walled run goes again");
    s.answer_job("run clone", work_of(SideName::A, |w| matches!(w, ArenaWork::RunClone { .. })), json!({}));
    pass_and_cut(&mut s);
    let a = side(&s, SideName::A);
    assert_eq!(a.suite, Some(Suite::Unrun { why: "it was cut twice in a row".into() }), "a passed walled run between");
    assert!(!a.cut && clone_jobs(&mut s, SideName::A).is_empty());
}

fn is_walls(w: &ArenaWork) -> bool {
    matches!(w, ArenaWork::Walls { .. })
}

#[test]
fn wall_tests_are_owed_only_while_the_project_is_morks_own_after_its_walled_phase_which_runs_again_if_none_ran() {
    // Its own project as the run was planned, no more as it ended: nothing runs outside the wall, and the walled run
    // counts, as verification's single walled run does for any other project.
    let mut s = sim();
    cloned_run(&mut s);
    let passed = ran("headA", Some(checks_run("headA", 0, &[])), Some(0), &[], Some(9));
    s.answer_job("run", work_of(SideName::A, is_run), walled(passed.clone()));
    assert!(s.open_jobs(work_of(SideName::A, is_walls)).is_empty());
    assert!(matches!(side(&s, SideName::A).suite, Some(Suite::Ran { passed: true, .. })));

    // Its own project only after the run was planned: its suite ran whole, with no phase, which recorded no wall tests.
    // The walled phase runs again in the same clone, as the train's does, then the wall tests.
    let mut s = sim();
    s.config.mork.project = Some(ProjectId::new("web"));
    cloned_run(&mut s);
    let finding = json!({"file": "web/src/a.ts", "line": 3, "summary": "lint"});
    let first = ran("headA", Some(checks_run("headA", 1, &[finding])), Some(0), &[], Some(9));
    s.answer_job("run", work_of(SideName::A, is_run), first);
    assert!(s.open_jobs(work_of(SideName::A, is_walls)).is_empty());
    assert_eq!(run_jobs(&mut s, SideName::A).len(), 1, "the walled phase again");
    assert!(clone_jobs(&mut s, SideName::A).is_empty(), "in the same runs' clone");
    assert_eq!((side(&s, SideName::A).checks, side(&s, SideName::A).suite), (None, None), "the first reports nothing");
    s.answer_job("run", work_of(SideName::A, |w| *w == run_work()), walled(passed));
    let a = side(&s, SideName::A);
    assert_eq!((a.checks, a.suite), (Some(Checks::Ran { passed: true, findings: Vec::new() }), None));
    let walls = |w: &ArenaWork| *w == ArenaWork::Walls { test: "npm test".into(), tests: Some(9) };
    let mut outside = ran("headA", None, Some(0), &[], None);
    outside["run"]["phase"] = json!("unwalled");
    s.answer_job("walls", work_of(SideName::A, walls), outside);
    let suite = Suite::Ran { passed: true, failures: Vec::new(), tail: Vec::new(), tests: Some(9) };
    assert_eq!(side(&s, SideName::A).suite, Some(suite));
}

#[test]
fn a_retry_after_a_cut_wall_test_run_keeps_its_command_and_its_results_replace_the_runs_before() {
    let mut s = sim();
    s.config.mork.project = Some(ProjectId::new("web"));
    cloned_run(&mut s);
    let passed = ran("headA", Some(checks_run("headA", 0, &[])), Some(0), &[], Some(9));
    s.answer_job("run", work_of(SideName::A, is_run), walled(passed));
    assert_eq!(side(&s, SideName::A).checks, Some(Checks::Ran { passed: true, findings: Vec::new() }));
    s.config.projects.get_mut(&ProjectId::new("web")).unwrap().test = "npm run other".into();
    let id = s.open_jobs(work_of(SideName::A, is_walls))[0].clone();
    s.apply(Event::JobRunning { id: id.clone() });
    s.apply(Event::JobEnded { id, end: JobEnd::Cut { session: SessionSeen::default() } });
    assert_eq!(side(&s, SideName::A).checks, None, "its retry runs them again");

    let owed = |w: &ArenaWork| *w == ArenaWork::RunClone { test: Some("npm test".into()) };
    s.answer_job("run clone", work_of(SideName::A, owed), json!({}));
    let finding = json!({"file": "web/src/a.ts", "line": 3, "summary": "lint"});
    let failed = ran("headA", Some(checks_run("headA", 1, &[finding])), Some(0), &[], Some(9));
    s.answer_job("run", work_of(SideName::A, |w| *w == run_work()), walled(failed));
    let finding = CheckFinding { at: "web/src/a.ts:3".into(), words: "lint".into() };
    let checks = Checks::Ran { passed: false, findings: vec![finding] };
    assert_eq!(side(&s, SideName::A).checks, Some(checks), "the retry's checks replace those of the run before");
    let walls = |w: &ArenaWork| *w == ArenaWork::Walls { test: "npm test".into(), tests: Some(9) };
    assert_eq!(s.open_jobs(work_of(SideName::A, walls)).len(), 1, "under the command owed to its submission");
}

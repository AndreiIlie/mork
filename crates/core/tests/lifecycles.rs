// fac-653: cards walked from start to done through `decide` alone, in memory: the two ways a card lands, and each
// way back to its builder before it lands.

mod common;

use common::{Sim, reply, sha};
use mork_core::decide::{Decision, Event, Intent};
use mork_core::queue::order::in_queue;
use mork_core::state::Change;
use mork_types::action::{ActionStatus, ActionWhat};
use mork_types::ask::AskKind;
use mork_types::card::{Landing, Stage};
use mork_types::lease::Pass;
use mork_types::lookback::Read;
use mork_types::protocol::ErrorCode;
use mork_types::state::{MessageKind, Sender, Settlement};
use mork_types::work::Purpose;
use mork_types::{AgentKey, Command, catalog, words};
use serde_json::{Value, json};

const LOCAL: &str = "web-1";
const PR: &str = "ex-1";

#[test]
fn only_an_orchestrator_can_wait_for_wakes() {
    let mut sim = Sim::new();
    for sender in [Sender::Operator, Sender::Agent("web-1/builder".into())] {
        let result = sim.cmd(sender, json!({"wakes": {}}));
        assert!(matches!(result, Err(e) if e.code == ErrorCode::Buzz && e.message.contains("`wakes`")));
    }
    let result = sim.cmd(Sender::Orchestrator("web".into()), json!({"wakes": {}}));
    assert!(matches!(result, Err(e) if e.code == ErrorCode::Refused && e.message == "`wakes` isn't decided here"));
}

fn finding() -> Value {
    json!({"file": "src/a.rs", "line": 3, "summary": "src/a.rs is wrong", "proof": "a proof"})
}

// The card's own seat is owed a turn for the engine's latest request to it in the card's room, which says `words`.
fn seat_asked(s: &Sim, card: &str, words: &str) {
    let seat = mork_core::messages::places::room_role(&s.state, &mork_types::CardId::new(card)).as_str();
    let requests: Vec<_> = s.engine_to(card, seat).into_iter().filter(|m| m.kind == MessageKind::Request).collect();
    let last = requests.last().map(|m| m.text.as_str()).unwrap_or_default();
    assert!(last.contains(words), "the {seat}'s last request isn't about {words:?}: {last}");
    assert!(s.owed(&format!("{card}/{seat}")), "{card}'s {seat} isn't woken");
}

// The submitted head passes its checks and, containing the base, is verification's candidate itself: no checks run
// again, and its round and its suite are owed side by side.
fn verifying(s: &mut Sim, card: &str) {
    assert_eq!(s.stage(card), Stage::Checks);
    s.checks(card, 0, &[]);
    assert_eq!(s.stage(card), Stage::Merging);
    assert!(matches!(s.card(card).landing, Some(Landing::Prepare(_))));
    s.candidate(card);
    assert_eq!(s.stage(card), Stage::Merging);
    assert!(matches!(s.card(card).landing, Some(Landing::Test(k)) if k.checked && k.commit == s.card(card).head));
    let again = s.open_jobs(|p| matches!(p, Purpose::TrainRun { checks: true, .. } | Purpose::Check { .. }));
    assert!(again.is_empty(), "the checked head's checks run again: {again:?}");
    assert!(!s.open_jobs(|p| matches!(p, Purpose::TrainRun { checks: false, .. })).is_empty(), "no suite owed");
}

// The local card's suite passes, which alone queues nothing; its round passes, verifying the fixes of the findings
// numbered `fixed`, and it lands by moving the base.
fn lands_locally(s: &mut Sim, card: &str, fixed: &[u64]) {
    s.suite(card, 0);
    assert_eq!(s.stage(card), Stage::Merging);
    assert!(matches!(s.card(card).landing, Some(Landing::Review(_))));
    assert!(!in_queue(&s.card(card)) && !s.landing_asked(card), "the suite alone queued {card}");
    s.round_asked(card);
    pass_and_land(s, card, fixed);
}

fn pass_and_land(s: &mut Sim, card: &str, fixed: &[u64]) {
    s.round_ends(card, fixed, &[]);
    assert_eq!(s.stage(card), Stage::Merging);
    assert!(in_queue(&s.card(card)), "the round's pass didn't queue {card}");
    let moved = s.action_of(|w| matches!(w, ActionWhat::MoveBase { card: c, .. } if c.as_str() == card));
    s.returned(&moved.id, Ok(json!({})));
    s.settle_actions();
    assert_eq!(s.stage(card), Stage::Done);
}

// The card's builder fixes what came back with head `head`, forked from `fork`, and the fix lands, its round
// verifying the fixes of the findings numbered `fixed`.
fn fix_lands(s: &mut Sim, card: &str, head: &str, fork: &str, fixed: &[u64]) {
    s.built(card, head, fork);
    verifying(s, card);
    lands_locally(s, card, fixed);
}

// The merge action and its run asked in one decision.
fn merge_asked(d: &Decision) -> bool {
    let merge = d.changes.iter().find_map(|c| match c {
        Change::PutAction(a) if matches!(a.what, ActionWhat::Merge { .. }) => Some(a.id.clone()),
        _ => None,
    });
    merge.is_some_and(|id| d.intents.contains(&Intent::RunAction { id }))
}

#[test]
fn a_local_card_lands_through_the_merge_queue() {
    let mut s = Sim::new();
    s.through_brief(LOCAL, "web");
    s.built(LOCAL, "h1", "base1");
    verifying(&mut s, LOCAL);
    lands_locally(&mut s, LOCAL, &[]);
    assert_eq!(s.state.landings.get("web"), Some(&1));
}

#[test]
fn a_blank_suite_skips_the_job_and_still_waits_for_review() {
    let mut s = Sim::new();
    let blank = " \t".to_owned();
    s.config.projects.get_mut("web").unwrap().test = blank.clone();
    s.through_brief(LOCAL, "web");
    s.built(LOCAL, "h1", "base1");
    s.checks(LOCAL, 0, &[]);
    s.state.passes.push(Pass { project: "web".into(), tree: format!("tree-{}", sha("h1")), command: vec![blank] });
    s.candidate(LOCAL);

    assert!(s.open_jobs(|p| matches!(p, Purpose::TrainRun { test: Some(_), .. })).is_empty());
    assert!(matches!(s.card(LOCAL).landing, Some(Landing::Review(_))));
    assert!(!in_queue(&s.card(LOCAL)) && !s.landing_asked(LOCAL));
    let view = mork_core::views::place::place(&s.state, LOCAL, None, &Default::default(), s.ctx());
    let suite = view.overview.unwrap().live.into_iter().find(|r| r.name == "Suite").unwrap();
    assert_eq!(suite.words, "no suite configured");
    assert!(!suite.working);
    let messages = s.messages(LOCAL);
    assert!(messages.iter().any(|m| m.headline == "no suite configured"));
    assert!(messages.iter().all(|m| m.headline != "the suite's pass remembered"));

    s.round_asked(LOCAL);
    pass_and_land(&mut s, LOCAL, &[]);
    assert!(s.journal.iter().all(|(_, kind, _, _)| kind != "suite.result"));
    assert_eq!(s.state.passes.len(), 1);
}

fn assert_pr_landing_status(s: &Sim, expected: &str) {
    let view = mork_core::views::place::place(&s.state, PR, None, &Default::default(), s.ctx());
    let land = view.card.as_ref().and_then(|c| c.pipeline.last());
    assert_eq!(land.and_then(|step| step.sub.as_deref()), Some(expected));
    let summary = view.overview.as_ref().and_then(|o| o.stages.last());
    assert_eq!(summary.map(|stage| stage.summary.as_str()), Some(expected));
}

#[test]
fn a_published_pr_merges_on_its_approval() {
    let mut s = Sim::new();
    s.through_brief(PR, "ex");
    s.built(PR, "h1", "base1");
    verifying(&mut s, PR);
    s.round_asked(PR);
    s.round_ends(PR, &[], &[]);
    assert_eq!(s.stage(PR), Stage::Merging);
    assert!(matches!(s.card(PR).landing, Some(Landing::Test(_))));
    assert!(!s.landing_asked(PR) && s.card(PR).pr.is_none(), "the round alone published {PR}");
    s.suite(PR, 0);
    assert_eq!(s.stage(PR), Stage::Merging);
    assert!(matches!(s.card(PR).landing, Some(Landing::Approval { verified: true, .. })));
    assert_eq!(s.card(PR).pr, Some(7));
    assert_pr_landing_status(&s, "PR #7 waits for your approval");
    let comment = s.action_of(|w| matches!(w, ActionWhat::Comment { .. }));
    s.returned(&comment.id, Ok(json!({})));
    let unapproved = s.pr_read(PR, false);
    assert!(!merge_asked(&unapproved));
    assert!(!s.has_action(|w| matches!(w, ActionWhat::Merge { .. })), "{PR} merges unapproved");
    assert_eq!(s.stage(PR), Stage::Merging);
    let approved = s.pr_read(PR, true);
    assert!(merge_asked(&approved), "the approval asked no merge");
    assert_eq!(s.stage(PR), Stage::Merging);
    let merge = s.action_of(|w| matches!(w, ActionWhat::Merge { .. }));
    s.returned(&merge.id, Ok(json!({"commit": common::sha("merged")})));
    assert_eq!(s.stage(PR), Stage::Done);
}

#[test]
fn manual_pr_lands_after_the_operator_merges_it() {
    for foreign in [false, true] {
        let mut s = Sim::new();
        s.config.projects.get_mut("ex").unwrap().forge = serde_json::from_value(json!({
            "kind":"github","owner":"example","repo":"repo","token":"/token"
        }))
        .unwrap();
        s.through_brief(PR, "ex");
        s.built(PR, "h1", "base1");
        verifying(&mut s, PR);
        s.round_asked(PR);
        s.round_ends(PR, &[], &[]);
        s.suite(PR, 0);
        assert!(!merge_asked(&s.pr_read(PR, true)));
        assert!(s.state.asks.values().any(|a| a.open && a.text.contains("review and merge my PR on GitHub")));
        assert_pr_landing_status(&s, "PR #7 waits for your merge");
        let c = s.card(PR);
        let seen = mork_types::work::PrSeen {
            pr: 7,
            state: mork_types::work::PrState::Merged,
            approved: false,
            head: if foreign { sha("foreign") } else { c.pushed.unwrap() },
            dest: Some("master".into()),
            merge_commit: Some(sha("merged")),
            merge_parents: vec![sha("base1"), sha("h1")],
        };
        s.apply(Event::PrRead { card: c.id, seen, before_merge: false });
        assert_eq!(s.stage(PR), Stage::Done);
        let row = &s.journal.iter().find(|(_, k, _, _)| k == "card.landed").unwrap().3;
        assert_eq!(row.get("submitted"), Some(&json!((!foreign).then(|| sha("h1")))));
        assert_eq!(row.get("round"), Some(&json!((!foreign).then_some(1))));
    }
}

#[test]
fn failed_checks_go_back_to_the_builder() {
    let mut s = Sim::new();
    s.through_brief(LOCAL, "web");
    s.built(LOCAL, "h1", "base1");
    assert_eq!(s.stage(LOCAL), Stage::Checks);
    s.checks(LOCAL, 1, &[finding()]);
    assert_eq!(s.stage(LOCAL), Stage::Build);
    seat_asked(&s, LOCAL, "Fix the checks' findings");
    fix_lands(&mut s, LOCAL, "h2", "base1", &[]);
}

#[test]
fn empty_lint_failure_stays_untrusted_and_reports_the_reason() {
    let mut s = Sim::new();
    s.through_brief(LOCAL, "web");
    s.built(LOCAL, "h1", "base1");
    s.answer_job(
        "checks",
        |p| matches!(p, mork_types::work::Purpose::Check { .. }),
        json!({
            "head": sha("h1"), "exit": 1, "report": {"status": 1, "findings": []},
            "folder_commit": "c1", "folder_dirty": false, "located": [],
            "failure_output": "lint: could not read the ruleset"
        }),
    );
    assert_eq!(s.stage(LOCAL), Stage::Checks);
    assert!(s.state.asks.values().any(|a| a.open
        && a.text.contains("exit 1 naming nothing")
        && a.text.contains("lint: could not read the ruleset")));
}

#[test]
fn a_failed_round_goes_back_to_the_builder() {
    let mut s = Sim::new();
    s.through_brief(LOCAL, "web");
    s.built(LOCAL, "h1", "base1");
    verifying(&mut s, LOCAL);
    s.round_asked(LOCAL);
    let review = s.review_card(LOCAL);
    seat_asked(&s, &review, "Use the `review-cards` skill to select topics from the current round's changed files");
    let unlisted = json!({"file": "src/caller.rs", "line": 3, "summary": "The caller breaks", "proof": "a proof"});
    s.round_ends(LOCAL, &[], &[finding(), unlisted]);
    assert_eq!(s.stage(LOCAL), Stage::Merging);
    s.proofs_copied();
    assert_eq!(s.stage(LOCAL), Stage::Merging, "the round's failure waits for the suite");
    s.suite(LOCAL, 0);
    assert_eq!(s.stage(LOCAL), Stage::Build);
    assert!(!s.owed(&format!("{LOCAL}/builder")), "failed round with findings must wait for triage");
    assert!(s.card(LOCAL).triage.is_some());
    s.operator(json!({"triage": {"card": LOCAL, "fix": ["1", "2"]}})).unwrap();
    assert!(!s.owed(&format!("{LOCAL}/builder")), "the fix request didn't wait for the base's import");
    s.imported(LOCAL);
    seat_asked(&s, LOCAL, "src/a.rs is wrong");
    seat_asked(&s, LOCAL, "The caller breaks");
    s.built(LOCAL, "h2", "base1");
    verifying(&mut s, LOCAL);
    s.suite(LOCAL, 0);
    s.round_asked(LOCAL);
    seat_asked(&s, &review, &format!("git diff refs/rounds/1 {}", common::sha("h2")));
    seat_asked(&s, &review, &format!("- Round 1: `{}`", common::sha("base1")));
    seat_asked(&s, &review, "Findings on unlisted files count like any other");
    pass_and_land(&mut s, LOCAL, &[1, 2]);
}

#[test]
fn a_failed_suite_goes_back_to_the_builder() {
    let mut s = Sim::new();
    s.through_brief(LOCAL, "web");
    s.built(LOCAL, "h1", "base1");
    verifying(&mut s, LOCAL);
    s.suite(LOCAL, 1);
    assert_eq!(s.stage(LOCAL), Stage::Merging, "the suite's failure waits for the round");
    s.round_asked(LOCAL);
    s.round_ends(LOCAL, &[], &[]);
    assert_eq!(s.stage(LOCAL), Stage::Build);
    assert!(!s.owed(&format!("{LOCAL}/builder")), "the fix request didn't wait for the base's import");
    s.imported(LOCAL);
    seat_asked(&s, LOCAL, "The suite failed (exit 1)");
    fix_lands(&mut s, LOCAL, "h2", "base1", &[]);
}

fn journaled<'a>(s: &'a Sim, kind: &str) -> Vec<&'a Value> {
    s.journal.iter().filter(|(_, k, _, _)| k == kind).map(|(_, _, _, data)| data).collect()
}

#[test]
fn a_rejected_work_result_settles_and_journals_as_failed() {
    for name in ["bundle", "check", "candidate", "train"] {
        let mut s = Sim::new();
        s.through_brief(LOCAL, "web");
        let jobs = match name {
            "bundle" => {
                s.turn(&format!("{LOCAL}/builder"), reply("built", "Built"));
                s.open_jobs(|p| matches!(p, Purpose::Bundle { refresh: None, .. }))
            }
            "check" => {
                s.built(LOCAL, "h1", "base1");
                s.open_jobs(|p| matches!(p, Purpose::Check { .. }))
            }
            "candidate" => {
                s.built(LOCAL, "h1", "base1");
                s.checks(LOCAL, 0, &[]);
                s.open_jobs(|p| matches!(p, Purpose::Candidate { .. }))
            }
            "train" => {
                s.built(LOCAL, "h1", "base1");
                verifying(&mut s, LOCAL);
                s.open_jobs(|p| matches!(p, Purpose::TrainRun { .. }))
            }
            _ => unreachable!(),
        };
        assert_eq!(jobs.len(), 1, "{name}");
        let job = &jobs[0];
        s.end_job(job, json!("wrong shape"));

        let Some(Settlement::Failed { words }) = s.state.jobs[job].settled.as_ref() else {
            panic!("the invalid {name} result did not settle failed");
        };
        let expected = if name == "bundle" { "its status.json isn't valid" } else { "its result isn't valid" };
        assert!(words.starts_with(expected), "{name}: {words}");
        let row = json!({"job": job, "how": {"outcome": "failed", "words": words}});
        assert_eq!(
            journaled(&s, "job.settled").into_iter().filter(|r| r["job"] == job.as_str()).collect::<Vec<_>>(),
            [&row]
        );

        if name == "bundle" {
            assert!(s.state.asks.values().any(|a| a.open && a.kind == AskKind::Error && a.text.contains(expected)));
        }
    }
}

// fac-970: the install's failure is no suite's result.
#[test]
fn a_failed_install_goes_back_to_the_builder_as_the_installs_failure() {
    let mut s = Sim::new();
    s.through_brief(LOCAL, "web");
    s.built(LOCAL, "h1", "base1");
    verifying(&mut s, LOCAL);
    s.install_failed(LOCAL, 1);
    assert_eq!(s.stage(LOCAL), Stage::Merging, "the install's failure waits for the round");
    s.round_asked(LOCAL);
    s.round_ends(LOCAL, &[], &[]);
    s.imported(LOCAL);
    seat_asked(&s, LOCAL, "The install failed (exit 1):\nINSTALL-OUTPUT exit 1");
    assert!(s.engine_to(LOCAL, "builder").iter().all(|m| !m.text.contains("The suite failed")));
    let head = s.card(LOCAL).head;
    assert_eq!(journaled(&s, "install.failed"), [&json!({"head": head, "commit": head, "exit": 1})]);
    assert!(journaled(&s, "suite.result").is_empty());
    assert!(s.state.passes.is_empty());
}

#[test]
fn an_install_that_could_not_run_holds_the_card_naming_the_install() {
    let mut s = Sim::new();
    s.through_brief(LOCAL, "web");
    s.built(LOCAL, "h1", "base1");
    verifying(&mut s, LOCAL);
    let before = s.engine_to(LOCAL, "builder").len();
    s.install_failed(LOCAL, 127);
    let held: Vec<_> = s.state.asks.values().filter(|a| a.open && a.kind == AskKind::Error).collect();
    assert!(held.iter().any(|a| a.text.contains("the install couldn't run (exit 127): INSTALL-OUTPUT")), "{held:?}");
    assert_eq!(s.engine_to(LOCAL, "builder").len(), before);
    assert!(journaled(&s, "install.failed").is_empty() && journaled(&s, "suite.result").is_empty());
}

#[test]
fn a_moved_base_is_joined_before_the_checks() {
    let mut s = Sim::new();
    s.through_brief(LOCAL, "web");
    s.tip = "base2";
    s.built(LOCAL, "h1", "base1");
    assert_eq!(s.stage(LOCAL), Stage::Build, "a head missing the base went to its checks");
    s.imported(LOCAL);
    assert_eq!(s.stage(LOCAL), Stage::Build);
    seat_asked(&s, LOCAL, "The base moved past this head's fork");
    fix_lands(&mut s, LOCAL, "h2", "base2", &[]);
}

#[test]
fn rebrief_drops_old_build_retries_and_wakes_the_builder_for_its_specification() {
    use common::reply;
    use mork_core::decide::{Event, JobEnd, SessionSeen};
    use mork_types::state::Owed;

    let builder = format!("{LOCAL}/builder");
    for cut_before_brief in [true, false] {
        let mut s = Sim::new();
        s.board(LOCAL, "web");
        s.operator(json!({"start": {"card": LOCAL, "difficulty": "3.5"}})).unwrap();
        s.settle_actions();
        let clone = s.open_jobs(|p| matches!(p, Purpose::Clone { .. }))[0].clone();
        s.end_job(&clone, json!({}));
        s.settle_actions();
        let mut recap = reply("brief-ready", "The plan");
        recap["hand"]["message"] = json!("- where: src\n---\nThe plan.");
        s.recap(LOCAL, recap);
        s.operator(json!({"approve": {"card": LOCAL}})).unwrap();

        let id = s.turn_started(&builder);
        let cut = Event::JobEnded { id, end: JobEnd::Cut { session: SessionSeen::default() } };
        if cut_before_brief {
            s.apply(cut.clone());
            assert!(matches!(s.state.agents[builder.as_str()].owed, Some(Owed::Retry { .. })));
        }
        s.operator(json!({"brief": {"card": LOCAL}})).unwrap();
        if !cut_before_brief {
            s.apply(cut);
        }
        assert!(matches!(s.state.agents[builder.as_str()].owed, Some(Owed::Wake)));
        // The replacement plan is agreed in a new session, whether the old turn ended before or after the brief.
        let fresh = s.state.agents[builder.as_str()].fresh.clone().expect("a re-brief replaces the builder's session");
        assert!(!fresh.pending && s.state.agents[builder.as_str()].session.is_none());
        let next = s.turn_started(&builder);
        let stdin = &s.state.jobs[&next].stdin;
        assert!(stdin.contains("is back at brief") && stdin.contains("This session is fresh"), "{stdin}");
    }
}

// why: a missing card in the start response is a test failure.
#[allow(clippy::unwrap_used)]
fn begin_lookback(s: &mut Sim, project: &str, read: Option<&str>) -> String {
    let mut cmd = json!({"lookback": {"project": project}});
    if let Some(read) = read {
        cmd["lookback"]["read"] = json!(read);
    }
    s.operator(cmd).unwrap()["lookback"]["card"].as_str().unwrap().to_owned()
}

fn clone_lookback(s: &mut Sim, card: &str) {
    s.settle_actions();
    s.answer_job(
        "look-back clone",
        |p| matches!(p, Purpose::Clone { card: c, .. } if c.as_str() == card),
        json!({"lookback": {}}),
    );
    assert_eq!(s.stage(card), Stage::Report);
}

#[test]
fn lookback_records_each_read_on_done_after_report_ready() {
    let mut s = Sim::new();
    let week = 7 * 86_400_000;
    for (name, read) in [(None, Read::Pulse), (Some("deep-sweep"), Read::DeepSweep)] {
        let card = begin_lookback(&mut s, "web", name);
        let started = s.card(&card).started_ms;
        let run = s.card(&card).lookback.unwrap();
        assert_eq!(run.read, read);
        assert_eq!(run.ended_since_ms, (read == Read::Pulse).then_some(started - week));
        clone_lookback(&mut s, &card);
        s.turn(&format!("{card}/foreman"), reply("report-ready", "Ready"));
        assert!(s.state.lookbacks.get("web").is_none_or(|reads| !reads.contains_key(&read)));
        s.operator(json!({"done": {"card": card}})).unwrap();
        let cursor = &s.state.lookbacks["web"][&read];
        assert_eq!(cursor.commit, Some(sha(s.tip)));
        assert_eq!(cursor.started_ms, Some(started));
    }
    let next = begin_lookback(&mut s, "web", Some("pulse"));
    let run = s.card(&next).lookback.unwrap();
    assert_eq!(run.from, Some(sha(s.tip)));
    assert_eq!(run.ended_since_ms, s.state.lookbacks["web"][&Read::Pulse].started_ms);
    assert_eq!(run.since_ms, None);
}

#[test]
fn dream_reads_corrections_since_the_previous_dream_started_or_a_week_back() {
    let mut s = Sim::new();
    let first = begin_lookback(&mut s, "web", Some("dream"));
    let started = s.card(&first).started_ms;
    assert_eq!(s.card(&first).lookback.unwrap().since_ms, Some(started - 7 * 86_400_000));
    clone_lookback(&mut s, &first);
    s.turn(&format!("{first}/foreman"), reply("report-ready", "Ready"));
    s.operator(json!({"done": {"card": first}})).unwrap();
    s.now += 86_400_000;
    let next = begin_lookback(&mut s, "web", Some("dream"));
    assert_eq!(s.card(&next).lookback.unwrap().since_ms, Some(started));
}

#[test]
fn lookback_refuses_a_retired_read_and_a_second_live_read() {
    let mut s = Sim::new();
    let error = s.operator(json!({"lookback": {"project": "web", "read": "merged"}})).unwrap_err();
    assert!(error.message.contains("unknown look-back read"));
    let card = begin_lookback(&mut s, "web", Some("pulse"));
    let error = s.operator(json!({"lookback": {"project": "web", "read": "deep-sweep"}})).unwrap_err();
    assert!(error.message.contains(&card));
}

#[test]
fn lookback_done_before_report_ready_leaves_the_cursor_unchanged() {
    let mut s = Sim::new();
    let first = begin_lookback(&mut s, "web", None);
    clone_lookback(&mut s, &first);
    s.turn(&format!("{first}/foreman"), reply("report-ready", "Ready"));
    s.operator(json!({"done": {"card": first}})).unwrap();
    let previous = s.state.lookbacks["web"][&Read::Pulse].clone();
    s.tip = "base2";
    for cloned in [false, true] {
        let card = begin_lookback(&mut s, "web", None);
        if cloned {
            clone_lookback(&mut s, &card);
            assert_eq!(s.card(&card).lookback.unwrap().through, Some(sha(s.tip)));
        }
        s.operator(json!({"done": {"card": card}})).unwrap();
        assert_eq!(s.stage(&card), Stage::Done);
        assert_eq!(s.state.lookbacks["web"][&Read::Pulse], previous);
    }
}

#[test]
fn lookback_fetches_a_bitbucket_project_with_a_cursor_while_idle() {
    let mut s = Sim::new();
    for project in ["web", "ex"] {
        let card = begin_lookback(&mut s, project, Some("deep-sweep"));
        clone_lookback(&mut s, &card);
        s.turn(&format!("{card}/foreman"), reply("report-ready", "Ready"));
        s.operator(json!({"done": {"card": card}})).unwrap();
    }
    s.settle_actions();
    s.now += 5 * 60 * 1000;
    s.apply(Event::Tick);
    let projects: Vec<_> = s
        .pending()
        .into_iter()
        .filter_map(|action| match action.what {
            ActionWhat::Fetch { project, .. } => Some(project),
            _ => None,
        })
        .collect();
    assert_eq!(projects, ["ex"]);
}

#[test]
fn proposal_notes_keep_ordered_literal_paths_under_the_seats_project() {
    let mut s = Sim::new();
    let card = begin_lookback(&mut s, "web", None);
    clone_lookback(&mut s, &card);
    let spec = catalog::find("notes.add", false).unwrap();
    let args =
        ["--file", "src/a,b.rs", "proposal", "Share the parser.", "--title", "Use one parser", "--file", "[src]"];
    let cmd = words::command(spec, &args.map(str::to_owned)).unwrap();
    assert!(Command::parse(&cmd, false).is_ok());
    let sender = Sender::Agent(AgentKey::new(format!("{card}/foreman")));
    let note = s.cmd(sender.clone(), cmd.clone()).unwrap();
    assert_eq!(note["notes.add"]["kind"], "proposal");
    assert_eq!(note["notes.add"]["project"], "web");
    assert_eq!(note["notes.add"]["card"], card);
    assert_eq!(note["notes.add"]["title"], "Use one parser");
    assert_eq!(note["notes.add"]["text"], "Share the parser.");
    assert_eq!(note["notes.add"]["files"], json!(["src/a,b.rs", "[src]"]));
    s.config.mork.project = Some("ex".into());
    let mut wrong_project = cmd;
    wrong_project["notes.add"]["project"] = json!("ex");
    let refusal = s.cmd(sender, wrong_project).unwrap_err();
    assert!(refusal.message.contains("this seat files notes under its own project"));
    let without_files = s
        .operator(json!({"notes.add": {
            "kind": "proposal", "project": "web", "title": "Group look-back notes", "text": "Group related work."
        }}))
        .unwrap();
    assert_eq!(without_files["notes.add"]["files"], json!([]));
}

#[test]
fn proposal_notes_refuse_wrong_fields_and_keep_the_smell_syntax() {
    let mut s = Sim::new();
    let invalid = [
        json!({"text": "Work", "kind": "proposal"}),
        json!({"text": "Work", "kind": "proposal", "title": " "}),
        json!({"text": "Work", "kind": "proposal", "title": "Title\nSubtitle"}),
        json!({"text": " ", "kind": "proposal", "title": "Title"}),
        json!({"text": "Work", "kind": "proposal", "title": "Title", "line": 1}),
        json!({"text": "Work", "kind": "proposal", "title": "Title", "why": "Reason"}),
        json!({"text": "Work", "kind": "proposal", "title": "Title", "file": "src/a.rs"}),
        json!({"text": "Work", "kind": "feedback", "title": "Title"}),
        json!({"text": "Work", "kind": "lesson", "title": "Title"}),
        json!({"text": "Work", "kind": "smell", "title": "Title", "file": "src/a.rs", "line": 1, "why": "Reason"}),
    ];
    for mut fields in invalid {
        fields["project"] = json!("web");
        assert!(s.operator(json!({"notes.add": fields})).is_err(), "{fields}");
    }
    let spec = catalog::find("notes.add", false).unwrap();
    let smell = ["smell", "Work", "--project", "web", "--file", "src/a,b.rs", "--line", "1", "--why", "Reason"];
    let cmd = words::command(spec, &smell.map(str::to_owned)).unwrap();
    assert_eq!(cmd["notes.add"]["file"], "src/a,b.rs");
    assert!(Command::parse(&cmd, false).is_ok());
    let note = s.operator(cmd).unwrap();
    assert_eq!(note["notes.add"]["file"], "src/a,b.rs");
    for kind in ["smell", "feedback", "lesson"] {
        let args = [kind, "Work", "--file", "src/a.rs", "--file", "src/b.rs"];
        assert!(words::command(spec, &args.map(str::to_owned)).is_err(), "{kind}");
    }
}

#[test]
fn smell_notes_keep_positional_file_line_and_why() {
    let mut s = Sim::new();
    let spec = catalog::find("notes.add", false).unwrap();
    let forms: &[&[&str]] = &[
        &["smell", "--text", "Duplicate parser", "--project", "web", "--file", "src/parser.rs", "42", "Can drift"],
        &["smell", "src/parser.rs", "42", "Can drift", "web", "--text", "Duplicate parser"],
        &[
            "smell",
            "--text",
            "Duplicate parser",
            "--project",
            "web",
            "--file",
            "src/parser.rs",
            "--line",
            "42",
            "Can",
            "drift",
        ],
    ];
    for form in forms {
        let args: Vec<_> = form.iter().map(|word| (*word).to_owned()).collect();
        let cmd = words::command(spec, &args).unwrap();
        let answer = s.operator(cmd).unwrap();
        let note = &answer["notes.add"];
        assert_eq!(note["file"], "src/parser.rs");
        assert_eq!(note["line"], 42);
        assert_eq!(note["why"], "Can drift");
    }
}

#[test]
fn a_passing_checks_report_sends_test_changes_to_the_round() {
    let mut s = Sim::new();
    s.through_brief(LOCAL, "web");
    s.built(LOCAL, "h1", "base1");
    let flag = "tests/example.rs:3 (base): deleted test in example";
    let head = sha("h1");
    let run = json!({"head": head, "exit": 0, "folder_dirty": false, "folder_commit": "c1", "located": [],
        "report": {"status": 0, "findings": [], "test_changes": [flag], "test_change_keys": ["edit"], "head": head, "base": sha("base1")}});
    s.answer_job("check", |p| matches!(p, Purpose::Check { .. }), run);
    s.settle_actions();
    s.candidate(LOCAL);
    s.round_asked(LOCAL);
    let id = s.review_card(LOCAL);
    seat_asked(&s, &id, flag);
    let review = s.card(&id).review.unwrap();
    assert_eq!(review.rounds[0].test_changes.keys, ["edit"]);
}

#[test]
fn round_requests_split_carried_test_edits_until_the_plan_changes() {
    let previous = "tests/edge.rs:3: modified assert_eq! in example";
    let modified = "tests/edge.rs:6: modified assert_eq! in example";
    let duplicate = "tests/edge.rs:7: modified assert_eq! in example";
    let deleted = "tests/edge: cases.rs:3 (base): deleted test in example";
    let fresh = "tests/edge.rs:8: modified assert_eq! in example";
    let unkeyed = "tests/old.rs:2 (base): deleted test in example";
    for (afresh, keyed) in [(false, true), (true, true), (false, false)] {
        let mut s = Sim::new();
        s.through_brief(LOCAL, "web");
        s.built(LOCAL, "h1", "base1");
        verifying(&mut s, LOCAL);
        let id = s.review_card(LOCAL);
        let review = s.state.cards.get_mut(id.as_str()).unwrap().review.as_mut().unwrap();
        let mut prior = review.rounds[0].clone();
        prior.verdict = Some(mork_types::review::Verdict::Failed);
        prior.test_changes.flags = [previous, deleted, fresh, unkeyed].map(str::to_owned).to_vec();
        prior.test_changes.keys = ["edit", "deletion", "old syntax", ""].map(str::to_owned).to_vec();
        let round = &mut review.rounds[0];
        round.n = 2;
        round.test_changes.flags = [modified, duplicate, deleted, fresh, unkeyed].map(str::to_owned).to_vec();
        if keyed {
            round.test_changes.keys = ["edit", "edit", "deletion", "new syntax", ""].map(str::to_owned).to_vec();
        }
        round.carried.insert("tests/old.rs".into(), "000000 0000".into());
        review.rounds.insert(0, prior);
        review.afresh = afresh.then_some(2);
        s.round_asked(LOCAL);

        let requests = s.engine_to(&id, "foreman");
        let text = &requests.iter().rev().find(|m| m.kind == MessageKind::Request).unwrap().text;
        let section = |heading: &str| text.split("\n\n").find(|part| part.starts_with(heading));
        let required = section("Existing test changes requiring written justification.").unwrap();
        assert!(required.contains(fresh) && required.contains(duplicate) && required.contains(unkeyed));
        assert!(!text.contains(previous));
        let carried = section("Carried test edits.");
        if afresh || !keyed {
            assert!(required.contains(modified) && required.contains(deleted));
            assert!(carried.is_none());
        } else {
            assert!(!required.contains(modified) && !required.contains(deleted));
            let carried = carried.unwrap();
            assert!(carried.contains(modified) && carried.contains(deleted));
            assert!(!carried.contains(fresh) && !carried.contains(duplicate) && !carried.contains(unkeyed));
        }
    }
}

#[test]
fn unchanged_test_flags_reference_the_round_that_listed_them() {
    let mut s = Sim::new();
    s.through_brief(LOCAL, "web");
    s.built(LOCAL, "h1", "base1");
    verifying(&mut s, LOCAL);
    let id = s.review_card(LOCAL);
    let review = s.state.cards.get_mut(id.as_str()).unwrap().review.as_mut().unwrap();
    let mut first = review.rounds[0].clone();
    first.asked = Some(10);
    first.verdict = Some(mork_types::review::Verdict::Failed);
    first.test_changes.flags = vec!["tests/edge.rs:3: modified assertion".into()];
    first.test_changes.keys = vec!["same edit".into()];
    let mut second = first.clone();
    second.n = 2;
    second.asked = Some(20);
    let third = &mut review.rounds[0];
    third.n = 3;
    third.test_changes.flags = vec!["tests/edge.rs:9: modified assertion".into()];
    third.test_changes.keys = first.test_changes.keys.clone();
    review.rounds.splice(..0, [first, second]);
    s.round_asked(LOCAL);

    let requests = s.engine_to(&id, "foreman");
    let text = &requests.iter().rev().find(|m| m.kind == MessageKind::Request).unwrap().text;
    assert!(text.contains("See the round 1 request for the full list"));
    assert!(!text.contains("modified assertion"));
}

#[test]
fn a_secret_in_the_submitted_history_stops_verification() {
    let mut s = Sim::new();
    s.through_brief(LOCAL, "web");
    s.built(LOCAL, "h1", "base1");
    let hit = "a credential, in fixture:2 (commit h1)";
    s.answer_job("check", |p| matches!(p, Purpose::Check { .. }), json!({"secret_hit": hit}));
    assert_eq!(s.stage(LOCAL), Stage::Build);
    assert!(s.card(LOCAL).gates.checking.is_none());
    assert!(s.open_jobs(|p| matches!(p, Purpose::Candidate { .. })).is_empty());
    seat_asked(&s, LOCAL, hit);
}

#[test]
fn forbidden_commit_wording_returns_a_submission_before_checks_or_verification() {
    for checks in [false, true] {
        let mut s = Sim::new();
        if !checks {
            s.config.projects.get_mut("web").unwrap().checks = None;
        }
        s.through_brief(LOCAL, "web");
        let builder = format!("{LOCAL}/builder");
        s.turn(&builder, reply("working", "Checkpoint"));
        s.take_with_internals(LOCAL, "h1", "base1", &["src/a.rs"], Some("`Generated with`"));
        assert_eq!(s.card(LOCAL).revisions, 0);
        assert_eq!(s.card(LOCAL).head, Some(sha("h1")));

        s.operator(json!({"say": {"place": LOCAL, "text": "Submit the build."}})).unwrap();
        s.turn(&builder, reply("built", "Built"));
        s.take_with_internals(LOCAL, "h1", "base1", &["src/a.rs"], Some("`Generated with`"));
        let card = s.card(LOCAL);
        assert_eq!(card.stage, Stage::Build);
        assert_eq!(card.revisions, 1);
        assert!(!card.gates.built_pending);
        assert!(card.gates.checking.is_none());
        assert!(s.open_jobs(|p| matches!(p, Purpose::Check { .. } | Purpose::Candidate { .. })).is_empty());
        assert!(!s.journal.iter().any(|(_, kind, _, _)| kind == "build.submitted"));
        seat_asked(&s, LOCAL, "in the commit messages: `Generated with`");

        s.built(LOCAL, "h2", "base1");
        assert_eq!(s.stage(LOCAL), if checks { Stage::Checks } else { Stage::Merging });
    }
}

#[test]
fn a_conflict_marker_returns_the_submission_before_checks_or_verification() {
    for checks in [false, true] {
        let mut s = Sim::new();
        if !checks {
            s.config.projects.get_mut("web").unwrap().checks = None;
        }
        s.through_brief(LOCAL, "web");
        s.turn(&format!("{LOCAL}/builder"), reply("built", "Built"));
        s.take_modified(LOCAL, "h1", "base1", &["src/a.rs"], |t| t.conflict_marker = Some("src/a.rs:5".into()));
        assert_eq!(s.stage(LOCAL), Stage::Build);
        assert!(!s.card(LOCAL).gates.built_pending);
        assert!(s.open_jobs(|p| matches!(p, Purpose::Check { .. } | Purpose::Candidate { .. })).is_empty());
        assert!(!s.journal.iter().any(|(_, kind, _, _)| kind == "build.submitted"));
        seat_asked(&s, LOCAL, "unresolved Git conflict marker at src/a.rs:5");

        s.built(LOCAL, "h2", "base1");
        assert_eq!(s.stage(LOCAL), if checks { Stage::Checks } else { Stage::Merging });
    }
}

#[test]
fn a_checks_report_without_a_findings_list_is_untrusted_on_exit_0() {
    for findings in [None, Some(json!("none"))] {
        let mut s = Sim::new();
        s.through_brief(LOCAL, "web");
        s.built(LOCAL, "h1", "base1");
        let head = sha("h1");
        let mut report = json!({"status": 0, "head": head, "base": sha("base1")});
        if let Some(findings) = findings {
            report["findings"] = findings;
        }
        let run = json!({"head": head, "exit": 0, "folder_dirty": false, "folder_commit": "c1", "located": [],
            "report": report});
        s.answer_job("check", |p| matches!(p, Purpose::Check { .. }), run);
        s.settle_actions();
        assert_eq!(s.card(LOCAL).gates.checks_waiting, Some(sha("h1")));
        assert!(s.open_jobs(|p| matches!(p, Purpose::Candidate { .. })).is_empty());
    }
}

fn publish_waiting_pr(s: &mut Sim, card: &str, head: &str) {
    s.through_brief(card, "ex");
    s.built(card, head, "base1");
    verifying(s, card);
    s.round_asked(card);
    s.round_ends(card, &[], &[]);
    s.suite(card, 0);
    assert!(matches!(s.card(card).landing, Some(Landing::Approval { verified: true, .. })));
}

#[test]
fn waiting_pr_auto_joins_on_conflicting_base_advance_and_stays_put_when_clean() {
    for manual in [false, true] {
        let mut s = Sim::new();
        if manual {
            s.config.projects.get_mut("ex").unwrap().forge = serde_json::from_value(json!({
                "kind":"github","owner":"example","repo":"repo","token":"/token"
            }))
            .unwrap();
        }
        publish_waiting_pr(&mut s, PR, "h1");
        let pushed = s.card(PR).pushed.unwrap();
        let approve_open = |s: &Sim| {
            s.state.asks.values().any(|a| a.open && a.place == PR && a.kind == mork_types::ask::AskKind::ApprovePr)
        };
        assert!(approve_open(&s));

        // Non-conflicting base advance leaves the waiting PR untouched.
        s.now += 5 * 60 * 1000;
        s.apply(Event::Tick);
        let fetch = s.action_of(|w| matches!(w, ActionWhat::Fetch { project, .. } if project == "ex"));
        s.returned(&fetch.id, Ok(json!({"base_tip": sha("base2"), "pr_conflicts": {}})));
        assert_eq!(s.stage(PR), Stage::Merging);
        assert!(matches!(s.card(PR).landing, Some(Landing::Approval { verified: true, .. })));
        assert!(approve_open(&s));
        assert!(s.card(PR).join.is_none());
        s.answer_job(
            "refresh",
            |p| matches!(p, Purpose::Bundle { card, refresh: Some(_), .. } if card == PR),
            json!({}),
        );

        // Conflicting base advance drops the approval wait, closes ApprovePr, and sends Join the base.
        s.now += 5 * 60 * 1000;
        s.apply(Event::Tick);
        let fetch = s.action_of(|w| matches!(w, ActionWhat::Fetch { project, .. } if project == "ex"));
        s.returned(
            &fetch.id,
            Ok(json!({
                "base_tip": sha("base3"),
                "pr_conflicts": { PR: [pushed, ["package-lock.json"]] }
            })),
        );
        assert_eq!(s.stage(PR), Stage::Build);
        assert!(s.card(PR).landing.is_none());
        assert!(!approve_open(&s));
        assert_eq!(s.card(PR).join.as_ref().map(|j| j.tip.clone()), Some(sha("base3")));
        let import = s.open_jobs(
            |p| matches!(p, Purpose::Bundle { card, base_in: Some(t), .. } if card == PR && *t == sha("base3")),
        );
        assert_eq!(import.len(), 1);
        s.imported(PR);
        seat_asked(&s, PR, "package-lock.json");
    }
}

#[test]
fn waiting_pr_auto_join_skips_stale_head_paused_card_and_started_merge() {
    let mut s = Sim::new();
    publish_waiting_pr(&mut s, PR, "h1");
    let pushed = s.card(PR).pushed.unwrap();

    // Stale pushed head in fetch result does not trigger a join.
    s.now += 5 * 60 * 1000;
    s.apply(Event::Tick);
    let fetch = s.action_of(|w| matches!(w, ActionWhat::Fetch { project, .. } if project == "ex"));
    s.returned(
        &fetch.id,
        Ok(json!({
            "base_tip": sha("base2"),
            "pr_conflicts": { PR: [sha("other-push"), ["a.rs"]] }
        })),
    );
    assert_eq!(s.stage(PR), Stage::Merging);

    // Paused card does not trigger a join.
    s.operator(json!({"stop": {"card": PR}})).unwrap();
    s.now += 5 * 60 * 1000;
    s.apply(Event::Tick);
    let fetch = s.action_of(|w| matches!(w, ActionWhat::Fetch { project, .. } if project == "ex"));
    s.returned(
        &fetch.id,
        Ok(json!({
            "base_tip": sha("base3"),
            "pr_conflicts": { PR: [pushed, ["a.rs"]] }
        })),
    );
    assert_eq!(s.stage(PR), Stage::Merging);
    assert!(s.card(PR).join.is_none());
    s.operator(json!({"resume": {"card": PR}})).unwrap();

    // A Started Merge action is not interrupted by a fetch conflict.
    let approved = s.pr_read(PR, true);
    assert!(merge_asked(&approved));
    let merge = s.action_of(|w| matches!(w, ActionWhat::Merge { card, .. } if card == PR));
    s.apply(Event::ActionStarted { id: merge.id.clone(), prepared: None });
    s.now += 5 * 60 * 1000;
    s.apply(Event::Tick);
    let fetch = s.action_of(|w| matches!(w, ActionWhat::Fetch { project, .. } if project == "ex"));
    s.returned(
        &fetch.id,
        Ok(json!({
            "base_tip": sha("base4"),
            "pr_conflicts": { PR: [pushed, ["a.rs"]] }
        })),
    );
    assert_eq!(s.stage(PR), Stage::Merging);
    assert!(s.card(PR).join.is_none());
}

#[test]
fn waiting_pr_auto_join_drops_a_pending_merge() {
    let mut s = Sim::new();
    publish_waiting_pr(&mut s, PR, "h1");
    let pushed = s.card(PR).pushed.unwrap();
    let approved = s.pr_read(PR, true);
    assert!(merge_asked(&approved));
    let merge = s.action_of(|w| matches!(w, ActionWhat::Merge { card, .. } if card == PR));
    assert_eq!(merge.status, ActionStatus::Pending);

    s.now += 5 * 60 * 1000;
    s.apply(Event::Tick);
    let fetch = s.action_of(|w| matches!(w, ActionWhat::Fetch { project, .. } if project == "ex"));
    s.returned(
        &fetch.id,
        Ok(json!({"base_tip": sha("base2"), "pr_conflicts": { PR: [pushed, ["package-lock.json"]] }})),
    );
    assert_eq!(s.stage(PR), Stage::Build);
    assert!(s.card(PR).landing.is_none());
    assert_eq!(s.state.actions[&merge.id].status, ActionStatus::Dropped);
}

#[test]
fn approval_merge_landing_fetches_when_another_pr_is_waiting() {
    let mut s = Sim::new();
    let other = "ex-99";
    s.board(other, "ex");
    publish_waiting_pr(&mut s, PR, "h1");
    publish_waiting_pr(&mut s, other, "h2");
    let approved = s.pr_read(PR, true);
    assert!(merge_asked(&approved));
    let merge = s.action_of(|w| matches!(w, ActionWhat::Merge { card, .. } if card == PR));
    s.returned(&merge.id, Ok(json!({"commit": sha("merged")})));
    assert_eq!(s.stage(PR), Stage::Done);
    // A new pending Fetch: the setup's Done ones don't count.
    let fetching = s.pending().iter().any(|a| matches!(&a.what, ActionWhat::Fetch { project, .. } if project == "ex"));
    assert!(fetching);
}

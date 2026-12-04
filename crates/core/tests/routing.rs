// why: invalid fixtures or refused setup commands fail their tests.
#![allow(clippy::unwrap_used)]

mod common;

use common::Sim;
use mork_types::config::{Cli, Effort, SOL};
use serde_json::{Value, json};

#[test]
fn start_validates_the_fixed_run_before_seating_agents() {
    use mork_types::card::Stage;
    let mut s = Sim::new();
    s.board("web-1", "web");
    s.operator(json!({"start": {"card":"web-1", "difficulty": "3.5"}})).unwrap();
    s.board("web-2", "web");
    let fixes = json!({"start": {"card":"web-2","fixes":"web-1", "difficulty": "3.5"}});
    assert!(s.operator(fixes.clone()).is_err());
    let target = s.state.cards.get_mut("web-1").unwrap();
    target.stage = Stage::Done;
    target.project = "ex".into();
    assert!(s.operator(fixes.clone()).is_err());
    s.state.cards.get_mut("web-1").unwrap().project = "web".into();
    s.operator(fixes).unwrap();
    assert_eq!(s.card("web-2").fixes.unwrap().run, 1);
    s.operator(json!({"close":{"card":"web-2","why":"scope","fault":"foreman"}})).unwrap();
    assert_eq!(s.journal.iter().find(|(_, k, _, _)| k == "card.closed").unwrap().3["fault"], "foreman");
}

type Histories = std::collections::BTreeMap<String, mork_core::views::quality::History>;
type Arm = mork_types::routing::Arm;

fn codex(model: &str, effort: Effort) -> Arm {
    Arm { cli: Cli::Codex, model: model.into(), effort }
}

struct Observation<'a> {
    project: &'a str,
    builder: &'a Arm,
    judge: &'a Arm,
    clean: bool,
    suite: Option<bool>,
}

fn observed(history: &mut Histories, o: Observation<'_>) {
    use mork_core::views::quality::{Event, History};
    let base = history.len() as i64 * 20;
    let id = format!("b-{base}");
    let rid = format!("r-{base}");
    let event = |n, kind: &str, data| Event { seq: base + n, time: 0, kind: kind.into(), data };
    let cost = |agent, job, a: &Arm, delta| json!({"agent":agent,"job":job,"model":a.model,"effort":a.effort,"cli":a.cli,"delta":delta,"ran":true});
    let mut rows = vec![
        event(1, "card.start", json!({"mode":"full"})),
        event(2, "cost", cost(format!("{id}/foreman"), "b", o.builder, 0)),
        event(3, "build.requested", json!({"job":"b"})),
        event(4, "build.submitted", json!({"head":"h"})),
    ];
    let agent = format!("{rid}/reviewer-1");
    let mut review = vec![
        event(5, "card.start", json!({"mode":"review","of":id})),
        event(6, "review.asked", json!({"n":1,"submitted":"h","commit":"c"})),
        event(7, "cost", cost(agent.clone(), "j", o.judge, 0)),
        event(
            8,
            "reply",
            json!({"agent":agent,"job":"j","round":1,"outcome":if o.clean{"review-pass"}else{"review-fail"}}),
        ),
        event(9, "review.verdict", json!({"n":1,"passed":o.clean})),
    ];
    if let Some(pass) = o.suite {
        rows.push(event(10, "suite.result", json!({"head":"h","commit":"c","passed":pass})));
    }
    if !o.clean {
        review.push(event(11, "review.verdict", json!({"n":2,"passed":true})));
    }
    rows.extend([event(12, "merge.tested", json!({})), event(13, "card.landed", json!({}))]);
    review.push(event(14, "review.ended", json!({"of":id})));
    history.insert(id, History { project: o.project.into(), rows, ..History::default() });
    history.insert(rid, History { project: o.project.into(), rows: review, ..History::default() });
}

#[test]
fn builder_credit_follows_the_first_verifications_fix_turns() {
    let mut review_terms = Vec::new();
    for (review_passed, suite_passed) in [(false, true), (true, false), (false, false), (true, true)] {
        let a = codex(SOL, Effort::High);
        let b = codex("gpt-6.2-astra", Effort::High);
        let mut rows = Histories::new();
        observed(
            &mut rows,
            Observation { project: "web", builder: &b, judge: &b, clean: review_passed, suite: Some(suite_passed) },
        );
        let run = rows.get_mut("b-0").unwrap();
        for e in &mut run.rows {
            e.seq *= 10;
        }
        for e in &mut rows.get_mut("r-0").unwrap().rows {
            e.seq *= 10;
        }
        let run = rows.get_mut("b-0").unwrap();
        for (seat, arm, seq) in [("builder-1", &a, 11), ("builder-2", &b, 13)] {
            let agent = format!("b-0/{seat}");
            run.rows.push(builder_spawn(seq, &agent, seat));
            run.rows.push(builder_cost(seq + 1, &agent, arm));
        }
        run.rows.extend([
            builder_cost(104, "b-0/builder-1", &a),
            routing_event(105, "build.submitted", json!({"head":"fixed"})),
            routing_event(121, "suite.result", json!({"head":"fixed","commit":"queue","passed":false})),
            builder_cost(122, "b-0/builder-2", &b),
            routing_event(123, "build.submitted", json!({"head":"queue-fixed"})),
        ]);
        run.rows.sort_by_key(|r| r.seq);
        let stats = mork_core::routing::observe::aggregate(0, &rows);
        let clean = f64::from(review_passed && suite_passed) * 0.5;
        let conditional = stats.suites.get(&a).copied().unwrap_or_default();
        assert_eq!(conditional.weight, f64::from(review_passed) * 0.5);
        assert_eq!(conditional.sum, clean);
        assert_eq!((stats.suites[&b].sum, stats.suites[&b].weight), (0.5, 0.5));
        review_terms.push(serde_json::to_value(&stats.fits["builder"]).unwrap());
    }
    assert_eq!(review_terms[0], review_terms[2]);
    assert_eq!(review_terms[1], review_terms[3]);
}

fn builder_spawn(seq: i64, agent: &str, deliverable: &str) -> mork_core::views::quality::Event {
    routing_event(seq, "child.spawned", json!({"agent": agent, "role": "builder", "deliverable": deliverable}))
}

fn routing_event(seq: i64, kind: &str, data: Value) -> mork_core::views::quality::Event {
    mork_core::views::quality::Event { seq, time: 0, kind: kind.into(), data }
}

fn builder_cost(seq: i64, agent: &str, a: &Arm) -> mork_core::views::quality::Event {
    routing_event(
        seq,
        "cost",
        json!({
            "agent":agent, "model":a.model, "effort":a.effort, "cli":a.cli, "ran":true, "checkout_writer":true
        }),
    )
}

#[test]
fn clean_review_failures_and_suite_failures_on_the_same_candidate_count_once() {
    use mork_core::routing::observe::aggregate;
    let a = codex(SOL, Effort::High);
    let mut rows = Histories::new();
    for i in 0..250 {
        observed(
            &mut rows,
            Observation { project: "web", builder: &a, judge: &a, clean: i % 5 != 0, suite: Some(i % 5 != 0) },
        );
    }
    let stats = aggregate(0, &rows);
    let board = mork_core::routing::report::leaderboard(&stats, Some("web"));
    assert!((board.builders[0].rate.mean - 0.8).abs() < 0.03);
    let mut failed = Histories::new();
    for i in 0..128 {
        let b = if i % 2 == 0 { codex("gpt-6.2-astra", Effort::High) } else { a.clone() };
        observed(
            &mut failed,
            Observation { project: "web", builder: &b, judge: &a, clean: true, suite: Some(i % 2 != 0) },
        );
    }
    let stats = aggregate(0, &failed);
    let board = mork_core::routing::report::leaderboard(&stats, Some("web"));
    assert_eq!(board.builders[0].arm, a);
    assert!(board.builders[0].rate.mean > board.builders[1].rate.mean);
}

#[test]
fn a_review_foreman_is_told_it_reaches_the_children_it_spawns() {
    let mut s = Sim::new();
    s.through_brief("web-1", "web");
    s.built("web-1", "h1", "base1");
    s.checks("web-1", 0, &[]);
    s.candidate("web-1");
    s.round_asked("web-1");
    let rc = s.review_card("web-1");
    let (_, prompt) = s.turn_started_with_argv(&format!("{rc}/foreman"), &["x"]);
    let reach = prompt.lines().find(|l| l.starts_with("Your messages reach")).unwrap();
    assert!(
        reach.contains("`reviewer-<n>` and `researcher-<n>` for each reviewer and researcher you spawn"),
        "{reach}"
    );
}

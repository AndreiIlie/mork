use super::{observe, posterior::Population, sample::Draw};
use crate::views::quality::{Event, History};
use mork_types::config::{Cli, Effort, OPUS, SOL};
use mork_types::routing::{Arm, Estimate, Levels, Metric, Statistics};
use serde_json::{Value, json};
use std::collections::BTreeMap;

fn arm(model: &str) -> Arm {
    Arm { cli: if model == SOL { Cli::Codex } else { Cli::Claude }, model: model.to_owned(), effort: Effort::High }
}

#[test]
fn beta_draws_repeat_and_preserve_the_mean() {
    let mut a = Draw::new("seat-1");
    let mut b = Draw::new("seat-1");
    let mut total = 0.0;
    for _ in 0..10000 {
        let draw = a.beta(0.09, 7.0);
        assert_eq!(draw, b.beta(0.09, 7.0));
        total += draw;
    }
    assert!((total / 10000.0 - 0.09).abs() < 0.006);
    assert_eq!(observe::decay(30 * 86_400_000, 0), 0.5);
    assert_eq!(crate::agents::pools::weekly_price(100), 0.02);
}

#[test]
fn global_and_leaf_estimates_shrink_observations_and_stay_finite() {
    let a = arm(SOL);
    let mut stats = Statistics::default();
    let counts = Levels {
        global: Estimate { sum: 10.0, weight: 10.0 },
        leaves: BTreeMap::from([("web".into(), Estimate { sum: 0.0, weight: 2.0 })]),
    };
    stats.outcomes.entry(("researcher".into(), Metric::Reliability)).or_default().insert(a.clone(), counts);
    let pop = Population { stats: &stats, role: "researcher", mean_index: 54.84 };
    let [g, l] = pop.levels(Metric::Reliability, &a, Some("web"));
    assert_eq!(g.weight, 17.0);
    assert_eq!(l.weight, 9.0);
    assert!((l.mean - 0.95 * 7.0 / 9.0).abs() < 1e-12);
    assert!(g.mean < 1.0);
    let prior = pop.levels(Metric::Catch, &a, Some("new"))[1];
    assert_eq!(prior.mean, 0.5);
    let zero = Levels { global: Estimate { sum: 0.0, weight: 2.0 }, leaves: Default::default() };
    stats.outcomes.entry(("researcher".into(), Metric::Cost)).or_default().insert(a.clone(), zero);
    let pop = Population { stats: &stats, role: "researcher", mean_index: 54.84 };
    assert_eq!(pop.levels(Metric::Cost, &a, Some("web"))[1].mean, 0.56);
}

fn history(mode: &str, rows: Vec<(i64, &str, Value)>) -> History {
    History {
        project: "web".into(),
        mode: mode.into(),
        legacy: None,
        rows: rows.into_iter().map(|(seq, kind, data)| Event { seq, time: 0, kind: kind.into(), data }).collect(),
    }
}

#[test]
fn sparse_partners_and_shared_difficulty_have_zero_synergy() {
    let mut counts = BTreeMap::new();
    for (model, partner, wins, weight) in [
        ("astra", "fable", 1.0, 19.0),
        ("neon", "fable", 8.0, 20.0),
        ("sol", "fable", 3.0, 15.0),
        ("sol", "opus", 12.0, 24.0),
    ] {
        counts.insert((model.to_owned(), partner.to_owned()), Estimate { sum: wins, weight });
    }
    assert!(super::posterior::fit_partners(counts.clone()).all(|(_, e)| e.synergy == 0.0));

    // Opus lifts both Sol and Neon by 0.3, with different amounts of evidence.
    counts.insert(("neon".into(), "opus".into()), Estimate { sum: 7.0, weight: 10.0 });
    assert!(super::posterior::fit_partners(counts).all(|(_, e)| e.synergy == 0.0));
}

#[test]
fn uneven_pair_weights_center_both_margins_before_shrinkage() {
    let mut counts = BTreeMap::new();
    let mut expected = BTreeMap::new();
    for (model, partner, weight, baseline, shift, excess) in [
        ("a", "x", 10.0, 0.6, -0.2, 1.0),
        ("a", "y", 20.0, 0.6, 0.1, -3.0),
        ("a", "z", 25.0, 0.6, 0.0, 2.0),
        ("b", "x", 70.0, 0.4, -0.2, -1.0),
        ("b", "y", 15.0, 0.4, 0.1, 3.0),
        ("b", "z", 8.0, 0.4, 0.0, -2.0),
    ] {
        let key = (model.to_owned(), partner.to_owned());
        expected.insert(key.clone(), excess / (weight + 7.0));
        counts.insert(key, Estimate { sum: (baseline + shift) * weight + excess, weight });
    }
    for (key, effect) in super::posterior::fit_partners(counts) {
        assert!((effect.synergy - expected[&key]).abs() < 1e-12, "{key:?}");
    }
}

fn cost(id: &str, job: &str, model: &str, delta: u64) -> Value {
    let arm = arm(model);
    json!({"agent":id,"job":job,"cli":arm.cli,"model":model,"effort":"high","ran":true,"by":"mork.toml","delta":delta})
}

#[test]
fn override_shadow_and_tools_follow_jobs_that_reached_the_model() {
    let agent = "a/researcher-1";
    let mut failed = cost(agent, "x", OPUS, 0);
    failed["ran"] = json!(false);
    let mut first = cost(agent, "a", SOL, 100);
    first["by"] = json!("operator");
    first["tools"] = json!({"calls":4,"failed":1});
    let mut next = cost(agent, "b", OPUS, 200);
    next["by"] = json!("operator");
    next["tools"] = json!({"calls":1,"failed":0});
    let rows = vec![
        (1, "card.start", json!({"mode":"report"})),
        (2, "route", json!({"agent":agent,"role":"researcher","mode":"shadow","pick":arm(SOL)})),
        (3, "cost", failed),
        (4, "cost", first),
        (5, "pick", json!({"agent":agent})),
        (6, "pick", json!({"agent":agent})),
        (7, "cost", next.clone()),
        (8, "cost", next),
        (9, "card.stage", json!({"stage":"done"})),
    ];
    let stats = observe::aggregate(0, &BTreeMap::from([("a".into(), history("report", rows))]));
    assert_eq!(stats.shadow["researcher"], [1, 1]);
    let reliability = &stats.outcomes[&("researcher".into(), Metric::Reliability)];
    assert_eq!((reliability[&arm(SOL)].global.sum, reliability[&arm(SOL)].global.weight), (0.75, 3.0));
    assert_eq!(reliability[&arm(OPUS)].global.weight, 1.0);
    assert_eq!(stats.outcomes[&("researcher".into(), Metric::Cost)][&arm(SOL)].global.sum, 0.0005);
}

#[test]
fn verification_charges_rework_to_round_one_and_scores_the_approved_planner() {
    let rows = vec![
        (1, "card.start", json!({"mode":"full"})),
        (2, "cost", cost("a/planner", "p", OPUS, 50)),
        (3, "reply", json!({"agent":"a/planner","outcome":"brief-ready"})),
        (4, "challenge.answered", json!({"objections":true})),
        (5, "brief.approved", json!({})),
        (6, "cost", cost("a/foreman", "initial", SOL, 500000)),
        (7, "build.requested", json!({"job":"initial"})),
        (8, "build.submitted", json!({"head":"abc"})),
        (12, "card.rebriefed", json!({})),
        (13, "cost", cost("a/foreman", "fix", OPUS, 2000000)),
        (16, "merge.tested", json!({})),
        (17, "card.landed", json!({})),
    ];
    let reviews = vec![
        (9, "card.start", json!({"of":"a","mode":"review"})),
        (10, "review.asked", json!({"n":1,"submitted":"abc"})),
        (11, "review.verdict", json!({"n":1,"named":[]})),
        (15, "review.verdict", json!({"n":2,"named":[]})),
    ];
    let mut cards = BTreeMap::from([("a".into(), history("full", rows)), ("r".into(), history("review", reviews))]);
    let stats = observe::aggregate(0, &cards);
    assert_eq!(stats.outcomes[&("foreman.work".into(), Metric::Cost)][&arm(SOL)].global.sum, 2.5);
    for (role, model, score) in [("foreman.work", SOL, 0.0), ("planner", OPUS, 0.125)] {
        let arm = arm(model);
        let expected = super::fit::learn(&[super::fit::Row::new(&arm, "web", 0.5, &[], score, 1.0)]);
        let key = format!("arm:{}", super::fit::arm_key(&arm));
        assert_eq!(stats.fits[role].terms[&key].mean, expected.terms[&key].mean);
    }
    assert_eq!(stats.partners[&("foreman.work".into(), SOL.into(), OPUS.into())].weight, 1.0);

    for history in cards.values_mut() {
        history.rows.retain(|e| e.kind != "build.requested");
    }
    let unmatched = observe::aggregate(0, &cards);
    assert_eq!(json!(unmatched.fits["planner"]), json!(stats.fits["planner"]));
    assert!(!unmatched.fits.contains_key("foreman.work"));
    assert!(unmatched.partners.is_empty());
}

#[test]
fn regression_links_use_the_landed_submission_and_the_one_accepted_panel() {
    for (landing, verdict, builder, reviewer) in [
        (json!({"after":"c2","submitted":"h","round":2}), true, true, true),
        (json!({"after":"c2","submitted":"h","round":null}), true, true, false),
        (json!({"after":"c2","submitted":null,"round":null}), true, false, false),
        (json!({"after":"c2"}), true, true, true),
        (json!({"after":"c2"}), false, true, false),
        (json!({"after":"foreign"}), true, false, false),
    ] {
        let orig = history(
            "full",
            vec![
                (1, "card.start", json!({"mode":"full","run":2})),
                (2, "cost", cost("a/foreman", "build", SOL, 100)),
                (3, "build.requested", json!({"job":"build"})),
                (4, "build.submitted", json!({"head":"h"})),
                (20, "card.landed", landing),
            ],
        );
        let mut review = vec![
            (5, "card.start", json!({"mode":"review","of":"a"})),
            (6, "review.asked", json!({"n":1,"submitted":"h","commit":"c1"})),
            (7, "cost", cost("r/reviewer-1", "old", OPUS, 100)),
            (8, "reply", json!({"agent":"r/reviewer-1","job":"old","round":1,"outcome":"review-pass"})),
            (9, "review.verdict", json!({"n":1,"passed":true})),
            (10, "review.asked", json!({"n":2,"submitted":"h","commit":"c2"})),
            (11, "cost", cost("r/reviewer-2", "new", SOL, 100)),
            (12, "reply", json!({"agent":"r/reviewer-2","job":"new","round":2,"outcome":"review-pass"})),
            (13, "cost", cost("r/reviewer-3", "failed", OPUS, 100)),
            (14, "reply", json!({"agent":"r/reviewer-3","job":"failed","round":2,"outcome":"review-fail"})),
        ];
        if verdict {
            review.push((15, "review.verdict", json!({"n":2,"passed":true})));
        } else {
            review.push((15, "review.superseded", json!({"n":2})));
        }
        let fixing = history(
            "full",
            vec![
                (30, "card.start", json!({"run":1,"fixes":{"card":"a","run":2}})),
                (40, "card.start", json!({"run":2,"fixes":{"card":"a","run":2}})),
            ],
        );
        let stats = observe::aggregate(
            0,
            &BTreeMap::from([("a".into(), orig), ("r".into(), history("review", review)), ("fix".into(), fixing)]),
        );
        assert_fit_penalty(&stats, "foreman.work", SOL, builder);
        assert_review_penalty(&stats, reviewer);
    }
}

#[test]
fn a_close_charges_only_the_explicitly_named_seats() {
    for fault in ["none", "builder", "planner", "review"] {
        let c = history(
            "full",
            vec![
                (1, "card.start", json!({"mode":"full"})),
                (2, "cost", cost("a/planner", "p", SOL, 1)),
                (3, "reply", json!({"agent":"a/planner","outcome":"brief-ready"})),
                (4, "brief.approved", json!({})),
                (5, "cost", cost("a/foreman", "f", OPUS, 1)),
                (6, "cost", cost("a/planner", "later", OPUS, 1)),
                (20, "card.closed", json!({"fault":fault})),
            ],
        );
        let r = history(
            "review",
            vec![
                (7, "card.start", json!({"mode":"review","of":"a"})),
                (8, "cost", cost("r/reviewer-1", "j", SOL, 1)),
                (9, "reply", json!({"agent":"r/reviewer-1","job":"j","round":1,"outcome":"review-fail"})),
            ],
        );
        let stats = observe::aggregate(0, &BTreeMap::from([("a".into(), c), ("r".into(), r)]));
        assert_fit_penalty(&stats, "foreman.work", OPUS, fault == "builder");
        assert_fit_penalty(&stats, "planner", SOL, fault == "planner");
        assert_review_penalty(&stats, fault == "review");
    }
}

fn assert_fit_penalty(stats: &Statistics, role: &str, model: &str, expected: bool) {
    let fit = stats.fits.get(role);
    assert_eq!(fit.is_some(), expected);
    if let Some(fit) = fit {
        let key = format!("arm:{}", super::fit::arm_key(&arm(model)));
        assert_eq!(fit.terms["base"].rows, 1.0);
        assert_eq!(fit.terms[&key].rows, 1.0);
        assert!(fit.terms[&key].mean < 0.0);
    }
}

fn assert_review_penalty(stats: &Statistics, expected: bool) {
    let rows = stats.outcomes.get(&("reviewer".into(), Metric::Catch));
    assert_eq!(rows.is_some(), expected);
    if let Some(rows) = rows {
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[&arm(SOL)].global.weight, 1.0);
        assert_eq!(rows[&arm(SOL)].global.sum, 0.0);
    }
}

#[test]
fn superseded_rounds_and_suites_on_other_candidates_supply_no_outcomes() {
    let c = history(
        "full",
        vec![
            (1, "card.start", json!({"mode":"full"})),
            (2, "cost", cost("a/foreman", "b1", OPUS, 1)),
            (3, "build.requested", json!({"job":"b1"})),
            (4, "build.submitted", json!({"head":"h1"})),
            (10, "cost", cost("a/foreman", "b2", SOL, 10)),
            (11, "build.requested", json!({"job":"b2"})),
            (12, "build.submitted", json!({"head":"h2"})),
            (14, "suite.result", json!({"head":"h2","commit":"other","passed":true})),
            (15, "suite.result", json!({"head":"h2","commit":"c2","passed":false})),
            (25, "merge.tested", json!({})),
            (26, "card.landed", json!({})),
        ],
    );
    let r = history(
        "review",
        vec![
            (5, "card.start", json!({"mode":"review","of":"a"})),
            (6, "review.asked", json!({"n":1,"submitted":"h1","commit":"c1"})),
            (7, "cost", cost("r/reviewer-1", "j1", OPUS, 1)),
            (8, "reply", json!({"round":1,"agent":"r/reviewer-1","job":"j1","outcome":"review-fail"})),
            (9, "review.superseded", json!({"n":1})),
            (13, "review.asked", json!({"n":2,"submitted":"h2","commit":"c2"})),
            (16, "cost", cost("r/reviewer-2", "j2", SOL, 1)),
            (17, "reply", json!({"round":2,"agent":"r/reviewer-2","job":"j2","outcome":"review-pass"})),
            (18, "review.verdict", json!({"n":2,"passed":true})),
            (24, "review.verdict", json!({"n":3,"passed":true})),
        ],
    );
    let stats = observe::aggregate(0, &BTreeMap::from([("a".into(), c), ("r".into(), r)]));
    let terms = &stats.fits["foreman.work"].terms;
    let earned = terms[&format!("arm:{}", super::fit::arm_key(&arm(SOL)))];
    assert_eq!(earned.rows, 1.0);
    assert!(earned.mean > 0.0);
    assert!(!terms.keys().any(|k| k.contains(OPUS)));
    let counts = &stats.suites[&arm(SOL)];
    for rate in [counts.pass, counts.given_clean] {
        assert_eq!((rate.sum, rate.weight), (0.0, 1.0));
    }
}

#[test]
fn catch_credits_the_bound_jobs_and_adjusts_for_topic_opportunity() {
    for k in [2, 3] {
        let mut rows = vec![(0, "card.start", json!({"mode":"review"})), (1, "review.asked", json!({"n":1}))];
        for i in 0..k {
            let by = format!("r/reviewer-{i}");
            let job = format!("j{i}");
            let topic = ["correctness and tests", "performance", "money, permissions or data integrity"][i];
            let base = 2 + 4 * i as i64;
            rows.push((base, "child.spawned", json!({"topic":topic,"agent":by})));
            rows.push((base + 1, "cost", cost(&by, &job, if i == 0 { SOL } else { OPUS }, 100)));
            rows.push((
                base + 2,
                "reply",
                json!({"agent":by,"job":job,"round":1,"outcome":if i==0 {"review-fail"} else {"review-pass"}}),
            ));
        }
        rows.extend([
            (15, "cost", cost("r/reviewer-0", "late", OPUS, 100)),
            (16, "reply", json!({"agent":"r/reviewer-0","job":"late","round":null,"outcome":"review-fail"})),
            (
                17,
                "review.verdict",
                json!({"n":1,"named":[{"n":1,"by":"reviewer-0","round":1},{"n":2,"by":"reviewer-0","round":1}]}),
            ),
            (18, "review.resolved", json!({"n":1})),
            (19, "review.resolved", json!({"n":2,"declined":true})),
        ]);
        let stats = observe::aggregate(0, &BTreeMap::from([("r".into(), history("review", rows))]));
        let catch = &stats.outcomes[&("reviewer".into(), Metric::Catch)];
        assert_eq!(catch[&arm(SOL)].leaves["correctness"].sum, 1.0);
        let performance = catch[&arm(OPUS)].leaves["performance"];
        assert_eq!(performance.sum, 0.0);
        assert!(performance.weight > 0.0 && performance.weight < 1.0 / (k - 1) as f64);
        let precision = stats.outcomes[&("reviewer".into(), Metric::Precision)][&arm(SOL)].global;
        assert_eq!((precision.sum, precision.weight), (1.0, 2.0));
        assert_eq!(super::lens("Design and simplicity"), "design");
        assert_eq!(super::lens("localization"), "other");
    }
}

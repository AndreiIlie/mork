use super::{fit, observe, posterior::Population};
use crate::views::quality::{Event, History};
use mork_types::config::{Cli, Effort, OPUS, SOL};
use mork_types::routing::{Arm, Estimate, Fit, Levels, Metric, Statistics, Term};
use serde_json::{Value, json};
use std::collections::BTreeMap;

fn arm(model: &str) -> Arm {
    Arm { cli: if model == SOL { Cli::Codex } else { Cli::Claude }, model: model.to_owned(), effort: Effort::High }
}

#[test]
fn decay_halves_in_thirty_days_and_full_spare_prices_at_the_floor() {
    assert_eq!(observe::decay(30 * 86_400_000, 0), 0.5);
    assert_eq!(crate::agents::pools::weekly_price(100), 0.02);
}

#[test]
fn an_inverted_effort_ladder_pools_by_precision_within_its_own_cli_track() {
    let opus = |cli, effort| Arm { cli, model: OPUS.into(), effort };
    let mut fit = Fit::default();
    // High is fitted far above xhigh on Claude; medium, low and max are untried and keep their priors.
    for (effort, mean, sd) in [(Effort::High, 0.6, 0.2), (Effort::Xhigh, -0.5, 0.1)] {
        fit.terms.insert(format!("arm:{}", fit::arm_key(&opus(Cli::Claude, effort))), Term { mean, sd, rows: 9.0 });
    }
    let z = |cli, effort| {
        let arm = opus(cli, effort);
        let index = mork_types::config::bench::benchmark(OPUS, effort).unwrap().0;
        fit::predict(Some(&fit), &arm, index, None, 0.5, 1.0).neutral
    };
    let raw = |effort, mean| fit::offset(mork_types::config::bench::benchmark(OPUS, effort).unwrap().0) + mean;
    let (high, xhigh) = (raw(Effort::High, 0.6), raw(Effort::Xhigh, -0.5));
    let (wh, wx) = (0.2f64.powi(-2), 0.1f64.powi(-2));
    let pooled = (high * wh + xhigh * wx) / (wh + wx);
    assert!(high > xhigh && pooled < raw(Effort::Max, 0.0));
    for effort in [Effort::High, Effort::Xhigh] {
        assert!((z(Cli::Claude, effort) - pooled).abs() < 1e-12, "{effort:?}");
    }
    // Efforts already in order keep their own estimate, the untried ones their benchmark prior.
    for effort in [Effort::Low, Effort::Medium, Effort::Max] {
        assert!((z(Cli::Claude, effort) - raw(effort, 0.0)).abs() < 1e-12, "{effort:?}");
    }
    let ladder = Effort::ALL.map(|effort| z(Cli::Claude, effort));
    assert!(ladder.windows(2).all(|w| w[0] <= w[1]));
    // A tried effort above the untried ones over it pulls their priors into its block.
    let mut fit = Fit::default();
    let medium = Term { mean: 1.0, sd: 0.2, rows: 9.0 };
    fit.terms.insert(format!("arm:{}", fit::arm_key(&opus(Cli::Claude, Effort::Medium))), medium);
    let untried = mork_types::config::bench::ARM_PRECISION;
    let block = [Effort::High, Effort::Xhigh, Effort::Max].map(|effort| raw(effort, 0.0));
    let pooled = (raw(Effort::Medium, 1.0) * wh + block.iter().sum::<f64>() * untried) / (wh + 3.0 * untried);
    assert!(pooled > block[2] && pooled > raw(Effort::Low, 0.0));
    for effort in [Effort::Medium, Effort::High, Effort::Xhigh, Effort::Max] {
        let index = mork_types::config::bench::benchmark(OPUS, effort).unwrap().0;
        let z = fit::predict(Some(&fit), &opus(Cli::Claude, effort), index, None, 0.5, 1.0).neutral;
        assert!((z - pooled).abs() < 1e-12, "{effort:?}");
    }
    // The same model on another CLI is a track of its own, untouched by Claude's evidence.
    let agy = Effort::ALL.into_iter().filter(|e| Cli::Agy.takes(OPUS, *e)).collect::<Vec<_>>();
    assert!(agy.contains(&Effort::High));
    for effort in agy {
        assert!((z(Cli::Agy, effort) - raw(effort, 0.0)).abs() < 1e-12, "{effort:?}");
    }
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
    assert!((g.mean - (0.9 * 7.0 + 10.0) / 17.0).abs() < 1e-12);
    assert!((l.mean - 0.95 * 7.0 / 9.0).abs() < 1e-12);
    let untried = Arm { effort: Effort::Low, ..a.clone() };
    assert_eq!(pop.levels(Metric::Reliability, &untried, Some("web"))[1].mean, 0.9);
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
    assert_eq!((reliability[&arm(SOL)].global.sum, reliability[&arm(SOL)].global.weight), (0.75, 1.0));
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
    assert_eq!(stats.outcomes[&("builder".into(), Metric::Cost)][&arm(SOL)].global.sum, 2.5);
    // The start logged no axes: both rows weigh 0.35 and teach the hardness slope nothing.
    // The planner's label is the builder's, whatever its objections and the return to brief.
    let learned = |stats: &Statistics, h: Option<f64>, weight: f64, clean: f64| {
        for (role, model) in [("builder", SOL), ("foreman.work", OPUS)] {
            let arm = arm(model);
            let expected = fit::learn(&[fit::Row::new(&arm, "web", h, &[], clean, weight)]);
            let key = format!("arm:{}", fit::arm_key(&arm));
            let terms = &stats.fits[role].terms;
            assert_eq!(terms[&key].mean, expected.terms[&key].mean);
            assert_eq!(terms[&key].rows, weight);
            assert_eq!(terms.contains_key("hardness"), h.is_some());
        }
    };
    learned(&stats, None, 0.35, 0.0);
    start_axes(&mut cards, json!({}));
    learned(&observe::aggregate(0, &cards), Some(0.5), 1.0, 0.0);
    start_axes(&mut cards, json!({"core":0.9}));
    learned(&observe::aggregate(0, &cards), Some(0.9), 1.0, 0.0);
    // A first judged review that passed is clean for both, the objections and the return to brief still there.
    let reviews = &mut cards.get_mut("r").unwrap().rows;
    reviews.retain(|e| e.data["n"] != 2);
    reviews.last_mut().unwrap().data["passed"] = json!(true);
    let stats = observe::aggregate(0, &cards);
    learned(&stats, Some(0.9), 1.0, 1.0);

    for history in cards.values_mut() {
        history.rows.retain(|e| e.kind != "build.requested");
    }
    let unmatched = observe::aggregate(0, &cards);
    assert_eq!(json!(unmatched.fits["foreman.work"]), json!(stats.fits["foreman.work"]));
    assert!(!unmatched.fits.contains_key("builder"));
}

fn start_axes(cards: &mut BTreeMap<String, History>, axes: Value) {
    cards.get_mut("a").unwrap().rows[0].data["axes"] = axes;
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
                (1, "card.start", json!({"mode":"full","run":2,"axes":{}})),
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
        assert_fit_penalty(&stats, "builder", SOL, builder);
        assert_review_penalty(&stats, reviewer);
    }
}

#[test]
fn a_close_charges_only_the_explicitly_named_seats() {
    for fault in ["none", "builder", "foreman", "planner", "review"] {
        let c = history(
            "full",
            vec![
                (1, "card.start", json!({"mode":"full","axes":{}})),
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
        assert_fit_penalty(&stats, "builder", OPUS, fault == "builder");
        assert_fit_penalty(&stats, "foreman.work", SOL, matches!(fault, "foreman" | "planner"));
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
    let run = |start: Value| {
        let c = history(
            "full",
            vec![
                (1, "card.start", start),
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
        observe::aggregate(0, &BTreeMap::from([("a".into(), c), ("r".into(), r)]))
    };
    let stats = run(json!({"mode":"full","axes":{}}));
    let terms = &stats.fits["builder"].terms;
    let earned = terms[&format!("arm:{}", super::fit::arm_key(&arm(SOL)))];
    assert_eq!(earned.rows, 1.0);
    assert!(earned.mean > 0.0);
    assert!(!terms.keys().any(|k| k.contains(OPUS)));
    let counts = &stats.suites[&arm(SOL)];
    for rate in [counts.pass, counts.given_clean] {
        assert_eq!((rate.sum, rate.weight), (0.0, 1.0));
    }
    // The same run without logged axes is a legacy run: its suite counts weigh 0.35 too.
    let legacy = run(json!({"mode":"full"}));
    let counts = &legacy.suites[&arm(SOL)];
    for rate in [counts.pass, counts.given_clean] {
        assert_eq!((rate.sum, rate.weight), (0.0, 0.35));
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

#[test]
fn quality_refits_on_the_selected_project_and_keeps_its_linked_picks() {
    let web = history(
        "full",
        vec![
            (1, "card.start", json!({"mode":"full"})),
            (2, "cost", cost("a/foreman", "b", SOL, 1)),
            (3, "card.closed", json!({"fault":"builder"})),
        ],
    );
    let linked = History {
        project: "unknown".into(),
        ..history(
            "review",
            vec![
                (4, "card.start", json!({"mode":"review","of":"a"})),
                (5, "route", json!({"agent":"r/reviewer-1","mode":"shadow","pick":arm(OPUS)})),
                (6, "cost", cost("r/reviewer-1", "r1", SOL, 1)),
            ],
        )
    };
    let mut other = History {
        project: "other".into(),
        ..history(
            "full",
            vec![
                (7, "card.start", json!({"mode":"full","axes":{}})),
                (8, "cost", cost("b/foreman", "b", SOL, 1)),
                (9, "card.closed", json!({"fault":"builder"})),
            ],
        )
    };
    other.rows.extend((10..30).map(|seq| Event {
        seq,
        time: 0,
        kind: "route".into(),
        data: json!({"agent":"b/foreman","mode":"auto","pick":arm(SOL)}),
    }));
    let mut cards = BTreeMap::from([("a".into(), web), ("b".into(), other), ("r".into(), linked)]);
    let all = super::report::leaderboard(&observe::aggregate(0, &cards), None);
    assert_eq!(all.picks.len(), 20);
    assert_eq!(all.picks[0].seq, 29);
    assert_eq!(all.builders[0].rate.weight, 1.35);

    let projects = super::report::scope(&mut cards, Some("web"), 0);
    assert_eq!(projects.into_iter().collect::<Vec<_>>(), ["other", "web"]);
    let web = super::report::leaderboard(&observe::aggregate(0, &cards), Some("web"));
    assert_eq!(web.builders[0].rate.weight, 0.35);
    let rate = web.builders[0].rate;
    assert!(rate.low < rate.mean && rate.mean < rate.high);
    assert_eq!(web.picks.len(), 1);
    let pick = &web.picks[0];
    assert_eq!((pick.seq, pick.agent.as_str(), pick.time_ms), (5, "r/reviewer-1", 0));
    assert_eq!(pick.pick, Some(arm(OPUS)));
    assert_eq!(pick.launched, Some(arm(SOL)));
}

#[test]
fn quality_reviewer_lenses_show_each_metrics_own_evidence_weight() {
    let mut stats = Statistics::default();
    let sol = arm(SOL);
    let opus = arm(OPUS);
    let correct = Estimate { sum: 2.0, weight: 3.0 };
    let performance = Estimate { sum: 4.0, weight: 5.0 };
    let global = Estimate { sum: 6.0, weight: 8.0 };
    stats.outcomes.insert(
        ("reviewer".into(), Metric::Catch),
        BTreeMap::from([
            (sol.clone(), Levels { global, leaves: BTreeMap::from([("correctness".into(), correct)]) }),
            (opus, Levels { global: performance, leaves: BTreeMap::from([("performance".into(), performance)]) }),
        ]),
    );
    stats.outcomes.insert(
        ("reviewer".into(), Metric::Precision),
        BTreeMap::from([(
            sol.clone(),
            Levels { global: performance, leaves: BTreeMap::from([("correctness".into(), performance)]) },
        )]),
    );
    let report = super::report::leaderboard(&stats, None);
    let correct = report.reviewers.iter().find(|slice| slice.lens.as_deref() == Some("correctness")).unwrap();
    assert_eq!(correct.rows.len(), 1);
    let row = &correct.rows[0];
    assert_eq!(row.arm, sol);
    assert_eq!((row.catch_rate.weight, row.precision.weight), (3.0, 5.0));
    let pop = Population { stats: &stats, role: "reviewer", mean_index: 55.0 };
    assert_eq!(row.catch_rate.mean, pop.levels(Metric::Catch, &sol, Some("correctness"))[1].mean);
    assert_eq!(row.precision.mean, pop.levels(Metric::Precision, &sol, Some("correctness"))[1].mean);
    assert!(row.precision.low < row.precision.mean && row.precision.mean < row.precision.high);
}

// why: a missing row or refused setup command fails the fixture.
#![allow(clippy::unwrap_used)]

mod common;

use common::{Sim, reply};
use mork_core::agents::models;
use mork_core::decide::{Event, JobEnd, SessionSeen};
use mork_types::config::{Cli, Effort, OPUS, RoutingMode, SOL};
use mork_types::review::DiffSize;
use mork_types::state::Sender;
use mork_types::usage::Limit;
use serde_json::{Value, json};

fn configured(role: &str, mode: &str, open: bool) -> Sim {
    let mut sim = Sim::new();
    let entry = json!({"cli":"codex","model":SOL,"efforts":["high"],"label":"sol"});
    sim.config.seats.insert(role.into(), serde_json::from_value(json!({"routing":mode,"wall":"full"})).unwrap());
    sim.config.picks = Some(
        serde_json::from_value(json!({
            "foreman":{"work":[entry]},"builder":[entry],"reviewer":{"inside":[entry]},"researcher":[entry]
        }))
        .unwrap(),
    );
    if open {
        let limit = Limit {
            cli: Cli::Codex,
            bucket: "account".into(),
            window: "week".into(),
            percent: Some(0),
            reached: false,
            resets_at: None,
            seen_ms: sim.now,
            account: None,
        };
        sim.state.limits.insert(limit.key(), limit);
    }
    sim
}

fn claude_week(s: &Sim, used: u32) -> Limit {
    use mork_types::usage::Account;

    Limit {
        cli: Cli::Claude,
        account: Some(Account { id: s.claude_account.unwrap().into(), plan: "max".into() }),
        bucket: "account".into(),
        window: "seven_day".into(),
        percent: Some(used),
        resets_at: Some(s.now / 1000 + 7 * 86_400 / 2),
        reached: false,
        seen_ms: s.now,
    }
}

fn routes<'a>(sim: &'a Sim, key: &str) -> Vec<&'a Value> {
    sim.journal.iter().filter(|(_, k, _, d)| k == "route" && d["agent"] == key).map(|r| &r.3).collect()
}

#[test]
fn start_routes_once_and_explicit_selections_win() {
    let key = "web-1/foreman";
    for (mode, open, explicit, expected) in [
        ("fixed", true, false, OPUS),
        ("shadow", true, false, OPUS),
        ("auto", true, false, SOL),
        ("auto", false, false, OPUS),
        ("auto", true, true, OPUS),
        ("shadow", true, true, OPUS),
    ] {
        let mut sim = configured("foreman", mode, open);
        sim.board("web-1", "web");
        let mut start = json!({"start":{"card":"web-1"}});
        if explicit {
            start["start"]["model"] = json!(OPUS);
            start["start"]["effort"] = json!("high");
        }
        sim.operator(start).unwrap();
        sim.settle_actions();
        let agent = &sim.state.agents[key];
        let launched = models::launching(&sim.state, &sim.config, agent).unwrap();
        assert_eq!(launched.model, expected, "{mode}, open {open}, explicit {explicit}");
        let rows = routes(&sim, key);
        assert_eq!(rows.len(), usize::from(mode == "shadow" || mode == "auto" && !explicit));
        if let Some(row) = rows.first() {
            if open {
                assert_eq!(row["pick"]["model"], SOL);
            } else {
                assert!(row["pick"].is_null());
                assert!(agent.choice.is_none() && agent.pending.is_none());
            }
        }
        if mode == "auto" && open && !explicit {
            assert_eq!(launched.effort, Effort::High);
            assert_eq!(agent.choice.as_ref().unwrap().by, "router");
        }
    }
}

fn submit_after_builder_repick(sim: &mut Sim) {
    sim.board("web-1", "web");
    sim.operator(json!({"start":{"card":"web-1"}})).unwrap();
    sim.settle_actions();
    let clone = sim.open_jobs(|p| matches!(p, mork_types::work::Purpose::Clone { .. }))[0].clone();
    sim.end_job(&clone, json!({}));
    sim.settle_actions();
    let mut plan_reply = reply("brief-ready", "Build the deliverable");
    plan_reply["hand"]["message"] = json!("Implement the deliverable.");
    sim.recap("web-1", plan_reply);
    let (challenge_job, _) =
        sim.turn_started_with_argv("web-1/builder-1", &["claude", "--model", OPUS, "--effort", "high"]);
    sim.apply(Event::JobEnded {
        id: challenge_job,
        end: JobEnd::Finished { reply: Ok(reply("working", "No objections")), session: SessionSeen::default() },
    });
    sim.operator(json!({"pick":{"agent":"web-1/builder-1","model":SOL,"effort":"high"}})).unwrap();
    sim.operator(json!({"approve":{"card":"web-1"}})).unwrap();
    sim.state.cards.get_mut("web-1").unwrap().axes = serde_json::from_value(json!({"rust":0.8})).unwrap();
    sim.operator(json!({"say": {"place":"web-1", "to":"builder-1", "text":"Build your deliverable."}})).unwrap();
    let (id, _) = sim.turn_started_with_argv("web-1/builder-1", &["codex", "-m", SOL, "--effort", "high"]);
    let session = SessionSeen { started: true, ..Default::default() };
    sim.apply(Event::JobEnded {
        id,
        end: JobEnd::Finished { reply: Ok(reply("built", "Deliverable built")), session },
    });
    sim.take("web-1", "h1", "base1", &["src/a.rs"]);
    sim.apply(Event::Tick);
    sim.turn("web-1/foreman", reply("built", "Submitted"));
    sim.take("web-1", "h1", "base1", &["src/a.rs"]);
}

#[test]
fn spawned_reviewer_verdict_identifies_its_round_job_and_router_choice() {
    let mut sim = configured("reviewer", "auto", true);
    sim.config
        .seats
        .insert("reviewer".into(), serde_json::from_value(json!({"inside":{"routing":"auto"},"wall":"full"})).unwrap());
    submit_after_builder_repick(&mut sim);
    sim.checks("web-1", 0, &[]);
    sim.candidate("web-1");
    sim.round_asked("web-1");
    let rc = sim.review_card("web-1");
    let key = format!("{rc}/reviewer-1");
    let foreman = format!("{rc}/foreman");
    let plan = mork_core::agents::turns::plan(&sim.state, &foreman.as_str().into(), sim.ctx(), false).unwrap();
    let choices = |role| plan.prompt.lines().find(|line| line.starts_with(role)).unwrap();
    assert_eq!(
        choices("For a reviewer:"),
        "For a reviewer: auto routing chooses model and effort. Omit selection flags."
    );
    assert!(choices("For a researcher:").contains(SOL));
    sim.turn_sending(
        &foreman,
        &[json!({"spawn":{"card":rc,"role":"reviewer","topic":"Runtime performance","task":"Review runtime",
            "model":OPUS,"effort":"xhigh","cli":"claude"}})],
        reply("working", "Review"),
    );
    let base = &sim.journal.iter().find(|(_, k, id, _)| k == "card.base" && id.as_deref() == Some(&rc)).unwrap().3;
    assert_eq!(base["base"], json!(common::sha("base1")));
    assert_eq!(base["at"], json!(common::sha("h1")));
    let [row]: [&Value; 1] = routes(&sim, &key).try_into().unwrap();
    assert_eq!(row["partners"], json!([SOL]));
    assert_eq!(row["leaf"], "performance");
    assert_eq!(row["topic"], "Runtime performance");
    assert_eq!(row["axes"], json!({"rust":0.8}));
    assert_eq!(row["hardness"], 0.8);
    assert_eq!(row["pick"]["effort"], "high");
    let (id, _) = sim.turn_started_with_argv(&key, &["codex", "-m", SOL, "--effort", "high"]);
    let end = JobEnd::Finished {
        reply: Ok(reply("review-pass", "Passed")),
        session: SessionSeen { started: true, ..Default::default() },
    };
    sim.apply(Event::JobEnded { id: id.clone(), end });
    for (kind, field, value) in
        [("cost", "by", json!("router")), ("cost", "ran", json!(true)), ("reply", "round", json!(1))]
    {
        let row = sim.journal.iter().find(|(_, k, _, r)| k == kind && r["job"] == id.as_str()).unwrap();
        assert_eq!(row.3[field], value);
    }
    let mut poster = mork_core::post::Poster::new(&sim.state, sim.now);
    models::reround(&mut poster, &rc.into());
    let seat = poster.agent(&key.as_str().into()).unwrap();
    let kept = seat.choice.unwrap();
    assert_eq!(
        (kept.by.as_str(), kept.effort, kept.phase),
        ("router", Effort::High, Some(mork_types::config::SeatPhase::Work))
    );
}

#[test]
fn auto_reviewer_hardness_uses_risk_tags_and_integrity_topic() {
    use mork_types::review::Verdict;

    let mut sim = configured("reviewer", "auto", true);
    sim.config
        .seats
        .insert("reviewer".into(), serde_json::from_value(json!({"inside":{"routing":"auto"},"wall":"full"})).unwrap());
    sim.through_brief("web-1", "web");
    sim.built("web-1", "h1", "base1");
    sim.checks("web-1", 0, &[]);
    sim.candidate("web-1");
    sim.round_asked("web-1");
    let card = sim.review_card("web-1");
    let review = sim.state.cards.get_mut(card.as_str()).unwrap().review.as_mut().unwrap();
    let mut second = review.open().unwrap().clone();
    review.rounds[0].verdict = Some(Verdict::Failed);
    second.n = 2;
    review.rounds.push(second);

    for (i, (lines, risks, topic, axes, expected)) in [
        (299, vec![], "Correctness", "rust=0.4", 0.4),
        (299, vec![mork_types::reply::Risk::Schema], "Correctness", "rust=0.4", 0.55),
        (300, vec![], "Correctness", "rust=0.4", 0.4),
        (20, vec![], "Money, permissions or data integrity", "rust=0.4", 0.55),
        (20, vec![], "Money, permissions or data integrity", "rust=0.8", 0.8),
    ]
    .into_iter()
    .enumerate()
    {
        sim.state.cards.get_mut("web-1").unwrap().risks = risks;
        sim.state.cards.get_mut(card.as_str()).unwrap().review.as_mut().unwrap().rounds[1].size =
            Some(DiffSize { lines, files: 1 });
        let cmd = json!({"spawn":{"card":card,"role":"reviewer","topic":topic,"task":"Read the diff","axes":axes}});
        let key = format!("{card}/reviewer-{}", i + 1);
        sim.cmd(Sender::Agent(format!("{card}/foreman").into()), cmd).unwrap();
        assert_eq!(routes(&sim, &key)[0]["hardness"], expected);
    }
}

#[test]
fn auto_reviewers_avoid_the_builders_family_across_clis() {
    use mork_core::routing::choose::{Inputs, Request};
    use mork_types::config::PickModel;

    let mut s = configured("reviewer", "auto", true);
    s.claude_account = Some("paid");
    let week = claude_week(&s, 0);
    s.state.limits.insert(week.key(), week);
    let codex = s.state.limits.values().find(|l| l.cli == Cli::Codex).unwrap().clone();
    let agy = Limit { cli: Cli::Agy, bucket: "3p".into(), ..codex.clone() };
    s.state.limits.insert(agy.key(), agy);
    let list = [(Cli::Claude, OPUS), (Cli::Agy, "claude-sonnet-5-5"), (Cli::Codex, SOL)]
        .map(|(cli, model)| PickModel { cli, model: model.into(), label: model.into(), efforts: vec![Effort::High] });
    let choose = |s: &Sim, mode| {
        let req = Request {
            agent: "branch-web-1/reviewer-1",
            run: 1,
            mode,
            role: "reviewer",
            audit: false,
            leaf: Some("correctness"),
            partners: &[OPUS.into()],
            hardness: 0.5,
            size: None,
        };
        Inputs::new(&s.state, s.ctx()).choose(&req, &s.config.seat("reviewer").unwrap(), &list, false)
    };
    let auto = choose(&s, RoutingMode::Auto);
    assert!(auto.candidates[..2].iter().all(|c| c.offer.quote.open && !c.eligible));
    assert_eq!(auto.best().unwrap().offer.model, SOL);
    assert!(choose(&s, RoutingMode::Shadow).candidates.iter().all(|c| c.eligible));

    s.state.limits.remove(&codex.key());
    let fallback = choose(&s, RoutingMode::Auto);
    assert!(fallback.candidates[..2].iter().all(|c| c.eligible));
    assert!(!fallback.candidates[2].eligible);
    assert!(fallback.best().unwrap().offer.model.starts_with("claude-"));
}

#[test]
fn start_validates_axes_and_the_fixed_run_before_seating_agents() {
    use mork_types::card::Stage;
    let mut s = configured("foreman", "auto", true);
    s.board("web-1", "web");
    for bad in ["", "rust=NaN", "rust=1.1", "rust=-1", "SQL=0.2", "rust=0.2,rust=0.3", "x", "x=0,"] {
        assert!(s.operator(json!({"start":{"card":"web-1","axes":bad}})).is_err(), "{bad}");
        assert!(!s.state.cards.contains_key("web-1"));
    }
    s.operator(json!({"start":{"card":"web-1","axes":"rust=0.2,sql=0.8"}})).unwrap();
    let start = s.journal.iter().find(|(_, k, _, _)| k == "card.start").unwrap();
    assert_eq!(start.3["axes"], json!({"rust":0.2,"sql":0.8}));
    assert_eq!(routes(&s, "web-1/foreman")[0]["hardness"], 0.8);
    s.board("web-2", "web");
    let fixes = json!({"start":{"card":"web-2","fixes":"web-1"}});
    assert!(s.operator(fixes.clone()).is_err());
    let target = s.state.cards.get_mut("web-1").unwrap();
    target.stage = Stage::Done;
    target.project = "ex".into();
    assert!(s.operator(fixes.clone()).is_err());
    s.state.cards.get_mut("web-1").unwrap().project = "web".into();
    s.operator(fixes).unwrap();
    assert_eq!(s.card("web-2").fixes.unwrap().run, 1);
    assert_eq!(routes(&s, "web-2/foreman")[0]["hardness"], 0.5);
    s.operator(json!({"close":{"card":"web-2","why":"scope","fault":"foreman"}})).unwrap();
    assert_eq!(s.journal.iter().find(|(_, k, _, _)| k == "card.closed").unwrap().3["fault"], "foreman");
}

#[test]
fn starts_reserve_immediately_at_zero_spare_and_at_the_floor() {
    for used in [0, 100] {
        let mut s = configured("foreman", "auto", true);
        let limit = s.state.limits.values_mut().next().unwrap();
        limit.percent = Some(used);
        limit.resets_at = Some((s.now + 120_000) / 1000);
        for id in ["web-1", "web-2", "web-3"] {
            s.board(id, "web");
            s.operator(json!({"start":{"card":id}})).unwrap();
            if id == "web-2" {
                for a in s.state.agents.values_mut() {
                    a.costs.insert("paid".into(), 100_000_000);
                }
            }
        }
        let price = |key| routes(&s, key)[0]["candidates"][0]["price"].as_f64().unwrap();
        let first = price("web-1/foreman");
        assert_eq!(first, if used == 0 { 0.02 } else { 0.1 });
        assert!(price("web-2/foreman") > first);
        assert_eq!(price("web-3/foreman"), first);
    }
}

#[test]
fn the_card_room_gets_the_selected_arms_reason_on_first_launch() {
    use mork_types::work::Purpose;
    for (mode, replaced) in [("auto", false), ("shadow", false), ("auto", true)] {
        let mut s = configured("foreman", mode, true);
        s.config.picks.as_mut().unwrap().foreman.work[0].efforts = vec![Effort::High, Effort::Xhigh];
        s.board("web-1", "web");
        s.operator(json!({"start":{"card":"web-1"}})).unwrap();
        s.settle_actions();
        let base = &s.journal.iter().find(|(_, k, _, _)| k == "card.base").unwrap().3;
        assert_eq!(base["base"], json!(common::sha(s.tip)));
        assert_eq!(base["at"], base["base"]);
        let id = s.open_jobs(|p| matches!(p, Purpose::Clone { .. }))[0].clone();
        s.end_job(&id, json!({}));
        s.settle_actions();
        let row = routes(&s, "web-1/foreman")[0];
        let why = row["why"].as_str().unwrap().to_owned();
        assert!(why.contains(SOL));
        // The journaled terms sum to each score, and the line's deltas to the gap between the two.
        let scores = row["candidates"].as_array().unwrap().iter().map(|c| {
            let sum = ["quality", "exploration", "rework", "spend"].iter().map(|k| c[k].as_f64().unwrap()).sum::<f64>();
            assert!((sum - c["score"].as_f64().unwrap()).abs() < 1e-12);
            sum
        });
        let scores = scores.collect::<Vec<_>>();
        assert!((why_sum(&why).abs() - (scores[0] - scores[1]).abs()).abs() < 1e-12, "{why}");
        if replaced {
            s.operator(json!({"pick":{"agent":"web-1/foreman","cli":"claude","model":OPUS,"effort":"high"}})).unwrap();
        }
        assert!(!s.messages("web-1").iter().any(|m| m.text == why));
        s.turn_started("web-1/foreman");
        assert_eq!(
            s.messages("web-1").iter().filter(|m| m.text == why).count(),
            usize::from(mode == "auto" && !replaced)
        );
        assert!(s.state.agents["web-1/foreman"].choice.as_ref().unwrap().why.is_none());
    }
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
    h: f64,
    clean: bool,
    suite: Option<bool>,
    review_cost: u64,
}

fn observed(history: &mut Histories, o: Observation<'_>) {
    use mork_core::views::quality::{Event, History};
    let base = history.len() as i64 * 20;
    let id = format!("b-{base}");
    let rid = format!("r-{base}");
    let event = |n, kind: &str, data| Event { seq: base + n, time: 0, kind: kind.into(), data };
    let cost = |agent, job, a: &Arm, delta| json!({"agent":agent,"job":job,"model":a.model,"effort":a.effort,"cli":a.cli,"delta":delta,"ran":true});
    let mut rows = vec![
        event(1, "card.start", json!({"mode":"full","axes":{"core":o.h}})),
        event(2, "cost", cost(format!("{id}/foreman"), "b", o.builder, 0)),
        event(3, "build.requested", json!({"job":"b"})),
        event(4, "build.submitted", json!({"head":"h"})),
    ];
    let agent = format!("{rid}/reviewer-1");
    let mut review = vec![
        event(5, "card.start", json!({"mode":"review","of":id})),
        event(6, "review.asked", json!({"n":1,"submitted":"h","commit":"c"})),
        event(7, "cost", cost(agent.clone(), "j", o.judge, o.review_cost)),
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
            Observation {
                project: "web",
                builder: &b,
                judge: &b,
                h: 0.5,
                clean: review_passed,
                suite: Some(suite_passed),
                review_cost: 0,
            },
        );
        let run = rows.get_mut("b-0").unwrap();
        for e in &mut run.rows {
            e.seq *= 10;
        }
        for e in &mut rows.get_mut("r-0").unwrap().rows {
            e.seq *= 10;
        }
        let run = rows.get_mut("b-0").unwrap();
        for (seat, arm, seq, h) in [("builder-1", &a, 11, 0.2), ("builder-2", &b, 13, 0.8)] {
            let agent = format!("b-0/{seat}");
            run.rows.push(builder_spawn(seq, &agent, seat, h));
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
        for (arm, expected) in [(&a, clean), (&b, 0.5)] {
            assert_eq!(stats.suites[arm].pass.weight, 0.5);
            assert_eq!(stats.suites[arm].pass.sum, expected);
        }
        let conditional = stats.suites[&a].given_clean;
        assert_eq!(conditional.weight, f64::from(review_passed) * 0.5);
        assert_eq!(conditional.sum, clean);
        review_terms.push(serde_json::to_value(&stats.fits["builder"]).unwrap());
        let pick = configured("builder", "auto", true);
        let rec = recommend(&pick, &stats, "builder", 0.5, None, 1, &[a, b]);
        if clean == 0.0 {
            assert!(rec.candidates[0].mean < rec.candidates[1].mean);
        }
    }
    assert_eq!(review_terms[0], review_terms[2]);
    assert_eq!(review_terms[1], review_terms[3]);
}

fn builder_spawn(seq: i64, agent: &str, deliverable: &str, hardness: f64) -> mork_core::views::quality::Event {
    routing_event(
        seq,
        "child.spawned",
        json!({"agent": agent, "role": "builder", "deliverable": deliverable, "axes": {"rust": hardness}}),
    )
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

fn recommend(
    s: &Sim,
    stats: &mork_types::routing::Statistics,
    role: &str,
    h: f64,
    size: Option<DiffSize>,
    run: u32,
    arms: &[Arm],
) -> mork_core::routing::choose::Recommendation {
    use mork_core::routing::choose::{Inputs, Request};
    let inputs = Inputs::new(&s.state, mork_core::decide::Ctx { routing: Some(stats), ..s.ctx() });
    let req = Request {
        agent: "web-1/foreman",
        mode: RoutingMode::Auto,
        run,
        role,
        audit: false,
        leaf: Some("web"),
        partners: &[],
        hardness: h,
        size,
    };
    let list = arms
        .iter()
        .map(|a| mork_types::config::PickModel {
            cli: a.cli,
            model: a.model.clone(),
            label: a.model.clone(),
            efforts: vec![a.effort],
        })
        .collect::<Vec<_>>();
    inputs.choose(&req, &s.config.seat("foreman").unwrap(), &list, false)
}

#[test]
fn clean_review_failures_and_suite_failures_on_the_same_candidate_count_once() {
    use mork_core::routing::observe::aggregate;
    let s = configured("foreman", "auto", true);
    let a = codex(SOL, Effort::High);
    let mut rows = Histories::new();
    for i in 0..250 {
        observed(
            &mut rows,
            Observation {
                project: "web",
                builder: &a,
                judge: &a,
                h: 0.5,
                clean: i % 5 != 0,
                suite: Some(i % 5 != 0),
                review_cost: 0,
            },
        );
    }
    let stats = aggregate(0, &rows);
    let r = recommend(&s, &stats, "builder", 0.5, None, 1, std::slice::from_ref(&a));
    assert!((r.best().unwrap().mean - 0.8).abs() < 0.03);
    assert_eq!(r.usual, 15.0);
    let mut failed = Histories::new();
    for i in 0..128 {
        let b = if i % 2 == 0 { codex("gpt-6.2-astra", Effort::High) } else { a.clone() };
        observed(
            &mut failed,
            Observation {
                project: "web",
                builder: &b,
                judge: &a,
                h: 0.5,
                clean: true,
                suite: Some(i % 2 != 0),
                review_cost: 0,
            },
        );
    }
    let stats = aggregate(0, &failed);
    let r = recommend(&s, &stats, "builder", 0.9, None, 1, &[a, codex("gpt-6.2-astra", Effort::High)]);
    assert!(r.candidates.iter().all(|c| c.score.is_finite()));
    assert!(r.candidates[1].suite < r.candidates[0].suite);
    assert!(!r.candidates[1].eligible && r.candidates[0].eligible);
}

#[test]
fn a_builder_with_a_lower_suite_rate_stays_gated_as_hardness_rises() {
    let s = configured("foreman", "auto", true);
    let arms = [codex(SOL, Effort::High), codex(SOL, Effort::Xhigh)];
    let mut rows = Histories::new();
    for (builder, passes) in arms.iter().zip([97, 85]) {
        for i in 0..232 {
            // Opposite project pass rates keep the pooled baseline neutral while both builders do well on web.
            let web_clean = i % 116 < 100;
            for (project, clean, suite) in [("web", web_clean, Some(i % 116 < passes)), ("ex", !web_clean, None)] {
                observed(
                    &mut rows,
                    Observation { project, builder, judge: &arms[0], h: 0.5, clean, suite, review_cost: 0 },
                );
            }
        }
    }
    let stats = mork_core::routing::observe::aggregate(0, &rows);
    let route = |h| recommend(&s, &stats, "builder", h, None, 1, &arms);
    let neutral = route(0.5);
    assert!((neutral.candidates[0].suite - 0.97).abs() < 0.003);
    assert!((neutral.candidates[1].suite - 0.85).abs() < 0.003);
    assert!(route(0.0).candidates[1].eligible);
    assert!(neutral.candidates[1].eligible, "its optimistic bound is within the neutral margin of the best estimate");
    assert!(
        !route(1.0).candidates[1].eligible,
        "neutral estimate {:?} and optimistic bound {:?}",
        neutral.candidates[0].neutral,
        neutral.candidates[1].upper
    );
    let mut gated = false;
    for h in 0..=100 {
        let r = route(f64::from(h) / 100.0);
        assert!(r.candidates[0].eligible);
        assert!(!gated || !r.candidates[1].eligible, "builder re-entered at hardness {h}%");
        gated = !r.candidates[1].eligible;
    }
}

#[test]
fn the_fit_separates_judges_projects_and_effort_and_keeps_hardness_decreasing() {
    let a = codex(SOL, Effort::High);
    let b = codex(SOL, Effort::Low);
    let strict = codex("gpt-6.2-astra", Effort::High);
    let mut rows = Histories::new();
    for (project, bonus) in [("web", 2), ("ex", 0)] {
        for (builder, skill) in [(&a, 2), (&b, 0)] {
            for (judge, leniency) in [(&strict, 0), (&a, 3)] {
                for (h, easier) in [(0.1, 0), (0.9, 1)] {
                    for i in 0..20 {
                        observed(
                            &mut rows,
                            Observation {
                                project,
                                builder,
                                judge,
                                h,
                                clean: i % 10 < 1 + bonus + skill + leniency + easier,
                                suite: None,
                                review_cost: 0,
                            },
                        );
                    }
                }
            }
        }
    }
    let stats = mork_core::routing::observe::aggregate(0, &rows);
    let terms = &stats.fits["builder"].terms;
    let t = |key: &str| terms[key].mean;
    assert!(t("hardness") <= -1.0);
    assert!(t("project:web") > t("project:ex"));
    assert!(t(&format!("arm:codex:{SOL}:high")) > t(&format!("arm:codex:{SOL}:low")));
    assert!(t(&format!("judge:codex:{SOL}:high")) > t("judge:codex:gpt-6.2-astra:high"));
    let s = configured("foreman", "auto", true);
    let r = recommend(&s, &stats, "builder", 0.5, None, 1, &[a, b]);
    assert!(r.candidates[0].mean > r.candidates[1].mean);
    assert_eq!(r.candidates[0].suite, 0.95);
}

#[test]
fn hardness_narrows_exploration_and_prices_rework_on_the_reviewers_pool() {
    let mut s = configured("foreman", "auto", true);
    let week = s.state.limits.values_mut().next().unwrap();
    week.resets_at = Some((s.now + 60_000) / 1000);
    let tried = codex(SOL, Effort::High);
    let payer = Arm { cli: Cli::Claude, model: "claude-fable-5-2".into(), effort: Effort::High };
    let mut rows = Histories::new();
    for i in 0..40 {
        observed(
            &mut rows,
            Observation {
                project: "web",
                builder: &tried,
                judge: &payer,
                h: 0.5,
                clean: i % 4 != 0,
                suite: None,
                review_cost: 80_000_000,
            },
        );
    }
    let stats = mork_core::routing::observe::aggregate(0, &rows);
    let arms = [codex(SOL, Effort::Low), codex(SOL, Effort::Max), codex("gpt-6.2-astra", Effort::Low)];
    let route = |h, run| recommend(&s, &stats, "builder", h, None, run, &arms);
    let easy = route(0.1, 1);
    assert!(easy.rework > easy.usual, "rework at the unread payer's price exceeds usual builder cost");
    assert_eq!(easy.candidates[0].offer.quote.price, 0.02);
    let expected = stats.rework[&(Cli::Claude, payer.model.clone())] * 0.10;
    assert!((easy.rework - expected).abs() < 1e-10);
    assert!(easy.candidates[0].neutral > easy.candidates[2].neutral);
    assert!(easy.candidates[2].eligible);
    assert!(route(0.5, 1).candidates[2].eligible, "an untried pair stays in at neutral hardness");
    let mut previously = vec![true; arms.len()];
    for h in 0..=100 {
        let r = route(h as f64 / 100.0, 1);
        for (old, c) in previously.iter_mut().zip(&r.candidates) {
            assert!(*old || !c.eligible);
            *old = c.eligible;
        }
        assert!(r.best().unwrap().eligible);
    }
    assert_score_progression(&s, &stats, &arms);
    assert_deterministic_exploration(&s, &stats, &tried);
}

fn assert_score_progression(s: &Sim, stats: &mork_types::routing::Statistics, arms: &[Arm]) {
    for role in ["foreman.work", "builder"] {
        let test = |h, list: &[Arm]| recommend(s, stats, role, h, None, 1, list);
        let gap = |r: &mork_core::routing::choose::Recommendation| r.candidates[1].score - r.candidates[0].score;
        let routes = [0.1, 0.5, 0.75, 0.9, 1.0].map(|h| test(h, &arms[..2]));
        assert!(
            routes.windows(2).all(|w| gap(&w[0]) < gap(&w[1])),
            "{role}: the strong pair's lead grows with hardness"
        );
        for h in [0.1, 0.5, 0.9] {
            assert_eq!(gap(&test(h, &arms[..2])), gap(&test(h, arms)));
        }
    }
}

// The fixture's one tried pair is Sol high; every other pair has only its benchmark prior.
fn assert_deterministic_exploration(s: &Sim, stats: &mork_types::routing::Statistics, tried: &Arm) {
    let arms = [codex(SOL, Effort::Low), codex("gpt-6.2-astra", Effort::Low), codex(SOL, Effort::Max), tried.clone()];
    let route = |h, list: &[Arm]| recommend(s, stats, "builder", h, None, 1, list);
    let neutral = route(0.5, &arms);
    assert!(neutral.candidates.iter().all(|c| c.terms.exploration == 0.0 && c.adjusted == c.mean));
    for (h, sign) in [(0.1, 1.0), (0.9, -1.0)] {
        let r = route(h, &arms);
        assert!(r.candidates.iter().all(|c| c.terms.exploration * sign > 0.0), "hardness {h}");
        let (known, unknown) = (&r.candidates[0], &r.candidates[1]);
        assert!(unknown.sd > known.sd, "an untried family is the less certain");
        assert!((unknown.terms.exploration - known.terms.exploration) * sign > 0.0, "hardness {h}");
    }
    // Easy work: the untried family's upside beats a better point estimate at a lower price.
    let cheap = &arms[..2];
    let easy = route(0.3, cheap);
    assert_eq!((route(0.5, cheap).winner, easy.winner), (Some(0), Some(1)));
    assert!(easy.candidates[0].mean > easy.candidates[1].mean && easy.candidates[0].own < easy.candidates[1].own);
    // Hard work: the tried effort beats the stronger untried one of its own track.
    let strong = &arms[2..];
    let hard = route(0.9, strong);
    assert_eq!((route(0.5, strong).winner, hard.winner), (Some(0), Some(1)));
    assert!(hard.candidates[0].mean > hard.candidates[1].mean && hard.candidates[0].sd > hard.candidates[1].sd);
    // Nothing is drawn: another run of the same seat scores the same.
    let again = recommend(s, stats, "builder", 0.3, None, 7, cheap);
    assert_eq!(
        again.candidates.iter().map(|c| c.score).collect::<Vec<_>>(),
        [easy.candidates[0].score, easy.candidates[1].score]
    );
}

// The signed deltas a why line prints, summed.
fn why_sum(why: &str) -> f64 {
    let (_, deltas) = why.split_once(" over ").unwrap().1.split_once(": ").unwrap();
    deltas.split(", ").filter_map(|part| part.rsplit_once(' ')?.1.parse::<f64>().ok()).sum()
}

fn assert_why_is_exact(r: &mork_core::routing::choose::Recommendation) {
    let Some(winner) = r.best() else { return };
    let next =
        r.candidates.iter().enumerate().filter(|(i, c)| c.eligible && Some(*i) != r.winner).map(|(_, c)| c.score);
    let Some(next) = next.reduce(f64::max) else { return };
    assert!((why_sum(&r.why) - (winner.score - next)).abs() < 1e-12, "{}", r.why);
}

#[test]
fn a_sweep_over_hardness_and_spare_keeps_exploration_signed_and_the_explanation_exact() {
    let mut s = configured("foreman", "auto", true);
    let tried = codex(SOL, Effort::High);
    let mut rows = Histories::new();
    for i in 0..40 {
        let clean = i % 4 != 0;
        observed(
            &mut rows,
            Observation {
                project: "web",
                builder: &tried,
                judge: &tried,
                h: 0.5,
                clean,
                suite: None,
                review_cost: 9_000_000,
            },
        );
    }
    let learned = mork_core::routing::observe::aggregate(0, &rows);
    let cold = mork_types::routing::Statistics::default();
    let arms =
        [codex(SOL, Effort::Low), tried, codex("gpt-6.2-astra", Effort::Medium), codex("gpt-6.1-terra", Effort::Xhigh)];
    for used in [0, 50, 100] {
        let week = s.state.limits.values_mut().next().unwrap();
        week.percent = Some(used);
        week.resets_at = Some((s.now + 3 * 86_400_000) / 1000);
        for (stats, role) in [&cold, &learned]
            .into_iter()
            .flat_map(|stats| ["foreman.work", "builder", "reviewer", "researcher"].map(|r| (stats, r)))
        {
            for h in (0..=10).map(|h| f64::from(h) / 10.0) {
                let r = recommend(&s, stats, role, h, None, 1, &arms);
                assert_why_is_exact(&r);
                for c in &r.candidates {
                    let t = c.terms;
                    assert_eq!(c.score, t.quality + t.exploration + t.rework + t.spend);
                    let signed = if role == "researcher" { 0.0 } else { (0.5 - h).signum() * f64::from(h != 0.5) };
                    assert!(t.exploration * signed >= 0.0 && (signed != 0.0 || t.exploration == 0.0), "{role} at {h}");
                }
            }
        }
    }
}

#[test]
fn equal_direct_spend_and_avoided_rework_cancel_at_the_payers_price() {
    let mut s = configured("foreman", "auto", true);
    let week = s.state.limits.values_mut().next().unwrap();
    week.resets_at = Some((s.now + 60_000) / 1000);
    let tried = codex(SOL, Effort::High);
    let arms = [codex(SOL, Effort::Low), codex(SOL, Effort::Max)];
    let other = Arm { cli: Cli::Claude, model: "claude-fable-5-2".into(), effort: Effort::High };
    // The payer shares the builders' pool at its floor price, then sits on an unread pool at the default price.
    for (payer, price) in [(&tried, 0.02), (&other, 0.10)] {
        let route = |review_cost| {
            let mut rows = Histories::new();
            for i in 0..40 {
                let clean = i % 4 != 0;
                observed(
                    &mut rows,
                    Observation {
                        project: "web",
                        builder: &tried,
                        judge: payer,
                        h: 0.5,
                        clean,
                        suite: None,
                        review_cost,
                    },
                );
            }
            let stats = mork_core::routing::observe::aggregate(0, &rows);
            let r = recommend(&s, &stats, "builder", 0.3, None, 1, &arms);
            let amount = stats.rework[&(payer.cli, payer.model.clone())];
            assert!((r.rework - amount * price).abs() < 1e-10);
            r
        };
        let first = route(1_000_000);
        let [cheap, strong] = [&first.candidates[0], &first.candidates[1]];
        assert_eq!(cheap.offer.quote.price, 0.02);
        // The strong pair's added spend equals the rework its better chance avoids at this round price.
        let round = (strong.own - cheap.own) / (strong.adjusted.ln() - cheap.adjusted.ln());
        let matched = route((1_000_000.0 * round / first.rework).round() as u64);
        let [cheap, strong] = [matched.candidates[0].terms, matched.candidates[1].terms];
        let (rework, spend) = (strong.rework - cheap.rework, strong.spend - cheap.spend);
        assert!(rework > 0.0 && (rework + spend).abs() < 1e-6, "{rework} against {spend}");
        let gap = matched.candidates[1].score - matched.candidates[0].score;
        assert!((gap - (strong.quality - cheap.quality) - (strong.exploration - cheap.exploration)).abs() < 1e-6);
        assert_why_is_exact(&matched);
    }
}

#[test]
fn weekly_prices_follow_time_left_and_quota_left() {
    const WEEK: i64 = 7 * 86_400_000;
    let mut s = configured("foreman", "auto", true);
    let stats = Default::default();
    let arms = [codex(SOL, Effort::High)];
    for (elapsed, used, expected) in [
        (WEEK / 100, 0, 0.099),
        (WEEK / 100, 2, 0.101_020),
        (WEEK / 5, 62, 0.210_526),
        (WEEK * 4 / 5, 62, 0.082),
        (3_600_000, 99, 9.940_476),
        (3_600_000, 100, 9.940_476),
    ] {
        let limit = s.state.limits.values_mut().next().unwrap();
        limit.percent = Some(used);
        limit.resets_at = Some((s.now + WEEK - elapsed) / 1000);
        let route = recommend(&s, &stats, "builder", 0.5, None, 1, &arms);
        let price = route.best().unwrap().offer.quote.price;
        assert!((price - expected).abs() < 0.000_001, "{used}% used at {elapsed}ms: {price}, expected {expected}");
    }
}

#[test]
fn claude_resets_reopen_fable_with_zero_spare() {
    let mut s = configured("foreman", "auto", true);
    s.claude_account = Some("paid");
    let mut week = claude_week(&s, 20);
    let fable = Limit {
        window: "seven_day_overage_included".into(),
        percent: Some(100),
        resets_at: Some(s.now / 1000 + 60),
        reached: true,
        ..week.clone()
    };
    s.state.limits.insert(week.key(), week.clone());
    s.state.limits.insert(fable.key(), fable);

    let stats = Default::default();
    let arms = [Arm { cli: Cli::Claude, model: "claude-fable-5-2".into(), effort: Effort::High }];
    let route = |s: &Sim| recommend(s, &stats, "builder", 0.5, None, 1, &arms);
    assert!(route(&s).best().is_none());
    s.now += 60_000;
    let reopened = route(&s).best().unwrap().offer.quote;
    assert!(reopened.open);
    assert_eq!(reopened.spare, 0);
    assert_eq!(reopened.price, 0.10);

    week.percent = Some(100);
    week.reached = true;
    s.state.limits.insert(week.key(), week.clone());
    let closed = route(&s);
    assert!(closed.best().is_none());
    assert!(closed.candidates[0].offer.quote.price > 0.10);
    s.now = week.reset_ms().unwrap();
    let reopened = route(&s).best().unwrap().offer.quote;
    assert_eq!(reopened.spare, 0);
    assert_eq!(reopened.price, 0.10);
}

#[test]
fn five_hour_prices_include_the_reset_horizon_and_survive_the_ceiling() {
    use mork_types::usage::Account;
    let mut s = configured("foreman", "auto", true);
    s.claude_account = Some("paid");
    let a = codex(SOL, Effort::High);
    let payer = Arm { cli: Cli::Claude, model: "claude-fable-5-2".into(), effort: Effort::High };
    let mut rows = Histories::new();
    observed(
        &mut rows,
        Observation {
            project: "web",
            builder: &a,
            judge: &payer,
            h: 0.5,
            clean: true,
            suite: Some(true),
            review_cost: 1_000_000,
        },
    );
    let stats = mork_core::routing::observe::aggregate(0, &rows);
    let amount = stats.rework[&(Cli::Claude, payer.model.clone())];
    let set = |s: &mut Sim, window: &str, used: u32, left: i64| {
        let l = Limit {
            cli: Cli::Claude,
            bucket: "account".into(),
            window: window.into(),
            percent: Some(used),
            reached: false,
            resets_at: Some((s.now + left) / 1000),
            seen_ms: s.now,
            account: Some(Account { id: "paid".into(), plan: "max".into() }),
        };
        s.state.limits.insert(l.key(), l);
    };
    set(&mut s, "week", 0, 60_000);
    set(&mut s, "fable", 95, 60_000);
    let quote = |s: &Sim| {
        let r = recommend(s, &stats, "builder", 0.5, None, 1, &[payer.clone(), a.clone()]);
        assert!((r.rework / amount - r.candidates[0].offer.quote.price).abs() < 1e-10);
        r.candidates[0].offer.quote
    };
    assert_eq!(quote(&s).short, 0.0);
    assert!(quote(&s).price > 0.09);
    set(&mut s, "5h", 25, 3_600_000);
    let low = quote(&s);
    set(&mut s, "5h", 45, 3_600_000);
    let higher = quote(&s);
    assert!(higher.short > low.short);
    set(&mut s, "5h", 45, 9_000_000);
    assert!(quote(&s).short > higher.short);
    set(&mut s, "5h", 88, 9_000_000);
    let edge = quote(&s);
    assert!(edge.open);
    set(&mut s, "5h", 89, 9_000_000);
    let closed = quote(&s);
    assert!(!closed.open);
    assert!(closed.price >= edge.price);
    assert_closed_candidate_keeps_winner(&s, &stats, Arm { effort: Effort::Max, ..payer });
}

fn assert_closed_candidate_keeps_winner(s: &Sim, stats: &mork_types::routing::Statistics, closed: Arm) {
    let arms = [codex(SOL, Effort::Low), codex("gpt-6.2-astra", Effort::Low), closed];
    let route = |list: &[Arm]| recommend(s, stats, "foreman.work", 0.5, None, 1, list);
    let open = route(&arms[..2]);
    let all = route(&arms);
    assert!(all.candidates[2].neutral > all.candidates[1].neutral);
    assert!(!all.candidates[2].eligible);
    assert!(all.candidates[1].eligible);
    assert_eq!(open.best().unwrap().arm(), all.best().unwrap().arm());
}

#[test]
fn the_builder_sees_the_foremans_pick_at_spawn() {
    let mut s = configured("builder", "auto", true);
    s.config.seats.insert(
        "foreman".into(),
        serde_json::from_value(json!({
            "cli":"codex","model":SOL,"effort":"high"
        }))
        .unwrap(),
    );
    s.board("web-1", "web");
    s.operator(json!({"start":{"card":"web-1"}})).unwrap();
    s.settle_actions();
    let clone = s.open_jobs(|p| matches!(p, mork_types::work::Purpose::Clone { .. }))[0].clone();
    s.end_job(&clone, json!({}));
    s.settle_actions();
    s.cut_builder("web-1");
    assert_eq!(routes(&s, "web-1/builder-1")[0]["partners"], json!([SOL]));
}

#[test]
fn auto_builders_avoid_the_foremans_family_after_the_quality_gate() {
    // The hardest card narrows the margin enough to gate the untried lowest index.
    for (model, effort, other_family_eligible) in [(OPUS, "high", true), ("claude-haiku-5-5", "low", false)] {
        let mut s = configured("builder", "auto", true);
        s.claude_account = Some("paid");
        let week = claude_week(&s, 0);
        s.state.limits.insert(week.key(), week);
        s.config.seats.insert(
            "foreman".into(),
            serde_json::from_value(json!({"cli":"codex","model":SOL,"effort":"high"})).unwrap(),
        );
        s.config.picks.as_mut().unwrap().builder = serde_json::from_value(json!([
            {"cli":"codex","model":SOL,"label":"Sol","efforts":["high"]},
            {"cli":"codex","model":"gpt-6.2-astra","label":"Astra","efforts":["high"]},
            {"cli":"claude","model":model,"label":"Other","efforts":[effort]},
        ]))
        .unwrap();
        s.board("web-1", "web");
        s.operator(json!({"start":{"card":"web-1","axes":"rust=1"}})).unwrap();

        s.settle_actions();
        let clone = s.open_jobs(|p| matches!(p, mork_types::work::Purpose::Clone { .. }))[0].clone();
        s.end_job(&clone, json!({}));
        s.settle_actions();
        s.operator(json!({"deliverables":{"card":"web-1","names":["Work"]}})).unwrap();
        s.cmd(
            Sender::Agent("web-1/foreman".into()),
            json!({"spawn":{"card":"web-1","role":"builder","deliverable":"Work","axes":"rust=1"}}),
        )
        .unwrap();
        let row = routes(&s, "web-1/builder-1")[0];
        assert_eq!(row["partners"], json!([SOL]));
        let candidates = row["candidates"].as_array().unwrap();
        assert!(candidates.iter().all(|c| c["open"] == true));
        assert_eq!(candidates[2]["eligible"], other_family_eligible);
        assert!(candidates[..2].iter().all(|c| c["eligible"] == !other_family_eligible));
        assert_eq!(row["pick"]["model"] == model, other_family_eligible);
    }
}

#[test]
fn reviewer_stake_responds_to_hardness_and_both_measured_dimensions() {
    let s = configured("reviewer", "auto", true);
    let stats = mork_core::routing::observe::aggregate(0, &Histories::new());
    let a = [codex(SOL, Effort::High)];
    let score = |h, lines, files| {
        recommend(&s, &stats, "reviewer", h, Some(DiffSize { lines, files }), 1, &a).best().unwrap().score
    };
    assert!(score(0.8, 100, 10) > score(0.2, 100, 10));
    assert!(score(0.5, 1000, 2) > score(0.5, 10, 2));
    assert!(score(0.5, 10, 20) > score(0.5, 10, 2));
}

#[test]
fn researcher_spawn_selection_follows_its_routing_mode() {
    for mode in ["fixed", "shadow", "auto"] {
        let mut sim = configured("researcher", mode, true);
        sim.through_brief("web-1", "web");
        let spawn = |sim: &mut Sim, options: Value| {
            let mut cmd = json!({"spawn":{"card":"web-1","role":"researcher","task":"Trace the caller"}});
            for (k, v) in options.as_object().unwrap() {
                cmd["spawn"][k] = v.clone();
            }
            sim.cmd(Sender::Agent("web-1/foreman".into()), cmd)
        };
        let plan = mork_core::agents::turns::plan(&sim.state, &"web-1/foreman".into(), sim.ctx(), false).unwrap();
        let choices = plan.prompt.lines().find(|line| line.starts_with("For a researcher:")).unwrap();
        assert_eq!(choices.contains(SOL), mode != "auto");
        assert!(choices.contains(mode));
        assert_eq!(spawn(&mut sim, json!({})).is_ok(), mode == "auto");
        assert_eq!(spawn(&mut sim, json!({"effort":"xhigh"})).is_ok(), mode == "auto");
        let key = if mode == "auto" { "web-1/researcher-2" } else { "web-1/researcher-1" };
        if mode != "auto" {
            spawn(&mut sim, json!({"model":SOL,"effort":"high"})).unwrap();
        }
        assert_eq!(routes(&sim, key).len(), usize::from(mode != "fixed"));
        let choice = sim.state.agents[key].choice.as_ref().unwrap();
        assert_eq!(choice.by, if mode == "auto" { "router" } else { "web-1/foreman" });
        assert_eq!((choice.model.as_str(), choice.effort), (SOL, Effort::High));
        sim.operator(json!({"pick":{"agent":key,"model":OPUS,"effort":"xhigh"}})).unwrap();
        let picked = models::launching(&sim.state, &sim.config, &sim.state.agents[key]).unwrap();
        assert_eq!((picked.model.as_str(), picked.effort), (OPUS, Effort::Xhigh));
    }
}

#[test]
fn manual_audit_passes_route_on_catch_and_other_reports_route_on_spend() {
    for (read, audit) in [(Some("pulse"), true), (Some("deep-sweep"), true), (Some("dream"), false), (None, false)] {
        let mut s = configured("foreman", "auto", true);
        s.config.seats.insert("researcher".into(), s.config.seats["foreman"].clone());
        let mut models = s.config.picks.as_ref().unwrap().researcher.clone();
        models[0].efforts.push(Effort::Medium);
        let picks = s.config.picks.as_mut().unwrap();
        picks.researcher.clone_from(&models);
        picks.foreman.report = models;
        let card = if let Some(read) = read {
            s.operator(json!({"lookback":{"project":"web","read":read}})).unwrap();
            "lookback-web-1"
        } else {
            s.board("web-1", "web");
            s.operator(json!({"start":{"card":"web-1","mode":"report"}})).unwrap();
            "web-1"
        };
        s.settle_actions();
        s.answer_job("report clone", |p| matches!(p, mork_types::work::Purpose::Clone { .. }), json!({}));
        s.settle_actions();
        let foreman = format!("{card}/foreman");
        let child = s
            .cmd(
                Sender::Agent(foreman.clone().into()),
                json!({"spawn":{"card":card,"role":"researcher","task":"Read the code","axes":"rust=0.55"}}),
            )
            .unwrap();
        let researcher = child["spawn"]["agent"].as_str().unwrap();
        for (agent, role, hardness) in [
            (&*foreman, "foreman.report", if audit { 0.8 } else { 0.5 }),
            (researcher, "researcher", if audit { 0.65 } else { 0.55 }),
        ] {
            let rows = routes(&s, agent);
            assert_eq!(rows.len(), 1, "{agent}");
            let row = rows[0];
            assert_eq!(row["role"], role);
            assert_eq!(row["hardness"], hardness);
            let why = row["why"].as_str().unwrap();
            assert_eq!(why.contains("quality "), audit);
            assert!(why.contains("benchmark and tool reliability floors"));
        }
    }
}

#[test]
fn spawn_axes_validate_and_replace_the_card_axes_for_one_child() {
    let mut s = configured("researcher", "auto", true);
    s.board("web-1", "web");
    s.operator(json!({"start":{"card":"web-1","axes":"rust=0.8,sql=0.6"}})).unwrap();
    s.settle_actions();
    s.answer_job("card clone", |p| matches!(p, mork_types::work::Purpose::Clone { .. }), json!({}));
    s.settle_actions();
    let sender = Sender::Agent("web-1/foreman".into());
    let spawn = |s: &mut Sim, words: &[&str]| {
        let spec = mork_types::catalog::find("spawn", false).unwrap();
        let words = ["web-1", "researcher", "Trace the caller"].into_iter().chain(words.iter().copied());
        let cmd = mork_types::words::command(spec, &words.map(str::to_owned).collect::<Vec<_>>()).unwrap();
        s.cmd(sender.clone(), cmd)
    };
    for bad in ["", "rust=NaN", "sql=0.2,sql=0.3"] {
        assert!(spawn(&mut s, &["--axes", bad]).is_err());
    }
    for (key, words, axes, hardness) in [
        ("web-1/researcher-1", [].as_slice(), json!({"rust":0.8,"sql":0.6}), 0.8),
        ("web-1/researcher-2", ["--axes", "docs=0.1,tests=0.4"].as_slice(), json!({"docs":0.1,"tests":0.4}), 0.4),
    ] {
        assert_eq!(spawn(&mut s, words).unwrap()["spawn"]["agent"], key);
        let rows = routes(&s, key);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["axes"], axes);
        assert_eq!(rows[0]["hardness"], hardness);
    }
    assert_eq!(json!(s.card("web-1").axes), json!({"rust":0.8,"sql":0.6}));
}

#[test]
fn an_untried_pair_passes_the_gate_a_proven_weak_one_fails() {
    let s = configured("foreman", "auto", true);
    let (best, weak) = (codex(SOL, Effort::High), codex("gpt-6.2-astra", Effort::Max));
    let mut rows = Histories::new();
    for i in 0..200 {
        for (builder, clean) in [(&best, i % 3 != 0), (&weak, i % 10 == 0)] {
            let o = Observation { project: "web", builder, judge: &best, h: 0.5, clean, suite: None, review_cost: 0 };
            observed(&mut rows, o);
        }
    }
    let stats = mork_core::routing::observe::aggregate(0, &rows);
    let untried = codex("gpt-6.1-terra", Effort::Max);
    let r = recommend(&s, &stats, "builder", 0.5, None, 1, &[best, weak, untried]);
    assert!(r.candidates[1].offer.index > r.candidates[2].offer.index);
    assert!(r.candidates[2].neutral < r.candidates[0].neutral);
    assert!(r.candidates[0].eligible && r.candidates[2].eligible);
    assert!(!r.candidates[1].eligible);
}

#[test]
fn fable_costs_its_sub_cap_rate_on_claude() {
    let s = configured("foreman", "auto", true);
    let pools = [
        (Cli::Claude, "claude-fable-5-2", 8.75),
        (Cli::Claude, OPUS, 3.5),
        (Cli::Codex, SOL, 7.35),
        (Cli::Agy, "gemini-4-neon", 3.5),
        (Cli::Agy, OPUS, 77.0),
    ];
    let arms = pools.map(|(cli, model, _)| Arm { cli, model: model.into(), effort: Effort::High });
    let stats = mork_types::routing::Statistics::default();
    let r = recommend(&s, &stats, "builder", 0.5, None, 1, &arms);
    let scales = r.candidates.iter().map(|c| c.offer.scale).collect::<Vec<_>>();
    assert_eq!(scales, pools.map(|(_, _, scale)| scale));
}

#[test]
fn design_and_performance_reviewers_explore_where_other_lenses_use_the_point_estimate() {
    use mork_core::routing::choose::{Inputs, Request};
    let s = configured("reviewer", "auto", true);
    let list = s.config.picks.as_ref().unwrap().reviewer.inside.clone();
    let exploration = |leaf, hardness| {
        let req = Request {
            agent: "branch-web-1/reviewer-1",
            run: 1,
            mode: RoutingMode::Auto,
            role: "reviewer",
            audit: false,
            leaf: Some(leaf),
            partners: &[],
            hardness,
            size: None,
        };
        let r = Inputs::new(&s.state, s.ctx()).choose(&req, &s.config.seat("reviewer").unwrap(), &list, false);
        let c = r.best().unwrap();
        assert!(c.sd > 0.0 && (0.0..=1.0).contains(&c.adjusted));
        c.terms.exploration
    };
    for lens in ["correctness", "integrity", "other"] {
        assert!(exploration(lens, 0.2) > 0.0);
        assert_eq!(exploration(lens, 0.5), 0.0);
        assert!(exploration(lens, 0.75) < 0.0);
    }
    for lens in ["design", "performance"] {
        assert!(exploration(lens, 0.2) > exploration("correctness", 0.2));
        assert!(exploration(lens, 0.5) > 0.0);
        assert_eq!(exploration(lens, 0.75), 0.0);
        assert!(exploration(lens, 1.0) < 0.0 && exploration(lens, 1.0) > exploration("correctness", 1.0));
    }
}

const SUPPORTING: [&str; 4] = ["researcher", "review-foreman", "baseline", "foreman.report"];

// Codex pairs on one pool, cheapest first from the second: 38.11, then 40.55, 42.54, 45.25, 52.43 and 54.84.
fn supporting_arms() -> [Arm; 6] {
    let terra = "gpt-6.1-terra";
    [
        codex(terra, Effort::Medium),
        codex(SOL, Effort::Low),
        codex(terra, Effort::High),
        codex(terra, Effort::Xhigh),
        codex(SOL, Effort::Medium),
        codex(SOL, Effort::High),
    ]
}

#[test]
fn supporting_seats_take_the_cheapest_pair_at_or_above_the_benchmark_floor() {
    let s = configured("researcher", "auto", true);
    let stats = mork_types::routing::Statistics::default();
    let arms = supporting_arms();
    let winner = |role, h| {
        let r = recommend(&s, &stats, role, h, None, 1, &arms);
        assert!(!r.candidates[0].eligible && r.candidates[0].own < r.candidates[1].own, "the cheapest is under 40");
        for c in &r.candidates {
            assert_eq!(c.reliability, Some(0.9), "an untried pair holds the cold-start estimate, which qualifies");
            assert_eq!(c.score, -c.own / r.usual);
        }
        assert_why_is_exact(&r);
        assert!(r.why.ends_with("among pairs meeting the benchmark and tool reliability floors"), "{}", r.why);
        r.winner.unwrap()
    };
    for role in SUPPORTING {
        assert_eq!(winner(role, 0.5), 1, "{role}");
    }
    for role in &SUPPORTING[1..] {
        assert_eq!(winner(role, 1.0), 1, "only a researcher's floor rises with hardness");
    }
    // The researcher's floor is 40 up to neutral hardness, then 40.6, 42.6, 45.4 and 50.
    for (h, pair) in [(0.0, 1), (0.5, 1), (0.53, 2), (0.63, 3), (0.77, 4), (1.0, 4)] {
        assert_eq!(winner("researcher", h), pair, "hardness {h}");
    }
}

#[test]
fn the_sampled_supporting_replay_keeps_its_winners() {
    use mork_types::routing::{Estimate, Levels, Metric, Statistics};
    // Fixed inputs from the routing report sampled for the plan: one open Gemini pool and its learned costs.
    let mut s = configured("foreman", "auto", true);
    let codex = s.state.limits.values().next().unwrap().clone();
    let gemini = Limit { cli: Cli::Agy, ..codex };
    s.state.limits.insert(gemini.key(), gemini);
    let sampled = [
        ("gemini-4-hydrogen", Effort::Low, 0.42),
        ("gemini-4-hydrogen", Effort::Medium, 0.91),
        ("gemini-4-neon", Effort::Low, 1.00),
        ("gemini-4-neon", Effort::Medium, 1.79),
        ("gemini-4-hydrogen", Effort::High, 2.12),
        ("gemini-4-neon", Effort::High, 2.74),
    ];
    let arms = sampled.map(|(model, effort, _)| Arm { cli: Cli::Agy, model: model.into(), effort });
    let mut stats = Statistics::default();
    for role in SUPPORTING {
        let costs = stats.outcomes.entry((role.into(), Metric::Cost)).or_default();
        for (arm, (_, _, cost)) in arms.iter().zip(sampled) {
            let global = Estimate { sum: cost * 1000.0, weight: 1000.0 };
            costs.insert(arm.clone(), Levels { global, leaves: Default::default() });
        }
    }
    let pick = |role, h| recommend(&s, &stats, role, h, None, 1, &arms).best().unwrap().arm();
    for role in SUPPORTING {
        assert_eq!(pick(role, 0.5), arms[1], "{role} takes Hydrogen medium, index 41.13, where Neon high ran before");
    }
    assert_eq!(pick("researcher", 0.7), arms[2], "floor 44 leaves Neon low, index 44.08");
    assert_eq!(pick("researcher", 1.0), arms[3], "floor 50 leaves Neon medium, cheaper than Hydrogen high");
}

// A researcher's turn: its pair, who chose it, and its tool calls with those that failed.
type Turn<'a> = (&'a Arm, &'a str, Option<(u64, u64)>);

fn researcher_run(rows: Vec<Turn<'_>>) -> mork_core::views::quality::History {
    use mork_core::views::quality::{Event, History};
    let event = |seq, kind: &str, data| Event { seq, time: 0, kind: kind.into(), data };
    let mut out = vec![event(1, "card.start", json!({"mode":"report","axes":{}}))];
    for (i, (a, by, tools)) in rows.into_iter().enumerate() {
        let mut cost = json!({"agent":"c/researcher-1","job":format!("j{i}"),"cli":a.cli,"model":a.model,
            "effort":a.effort,"ran":true,"by":by,"delta":0});
        if let Some((calls, failed)) = tools {
            cost["tools"] = json!({"calls":calls,"failed":failed});
        }
        out.push(event(2 + i as i64, "cost", cost));
    }
    out.push(event(90, "card.stage", json!({"stage":"done"})));
    History { project: "web".into(), mode: "report".into(), rows: out, ..History::default() }
}

#[test]
fn failed_tool_calls_disqualify_a_cheaper_pair_and_an_operator_repick_alone_does_not() {
    use mork_types::routing::Metric;
    let s = configured("researcher", "auto", true);
    let arms = supporting_arms();
    let (cheap, steady) = (&arms[1], &arms[5]);
    let healthy = || {
        let runs = (0..30).map(|i| (format!("ok-{i}"), researcher_run(vec![(steady, "mork.toml", Some((10, 0)))])));
        runs.collect::<Histories>()
    };
    let route = |cards: &Histories| {
        let stats = mork_core::routing::observe::aggregate(0, cards);
        let r = recommend(&s, &stats, "researcher", 0.5, None, 1, &arms);
        let measured = stats.outcomes.get(&("researcher".into(), Metric::Reliability)).and_then(|rows| rows.get(cheap));
        (r.winner.unwrap(), r.candidates[1].reliability.unwrap(), measured.map(|l| (l.global.sum, l.global.weight)))
    };
    assert_eq!(route(&healthy()).0, 1);

    let mut repicked = healthy();
    for i in 0..3 {
        let rows = vec![(cheap, "mork.toml", Some((10, 0))), (steady, "operator", None)];
        repicked.insert(format!("repick-{i}"), researcher_run(rows));
    }
    let (winner, reliability, measured) = route(&repicked);
    assert_eq!((winner, measured), (1, Some((3.0, 3.0))), "a re-pick adds no reliability observation");
    assert!(reliability >= 0.9);

    let mut failing = healthy();
    for i in 0..3 {
        failing.insert(format!("bad-{i}"), researcher_run(vec![(cheap, "mork.toml", Some((10, 5)))]));
    }
    let (winner, reliability, measured) = route(&failing);
    assert_eq!(measured, Some((1.5, 3.0)));
    assert!(reliability < 0.9);
    assert_eq!(winner, 2, "the next cheapest qualifier takes over");

    // One measured pair's failures leave the untried pairs eligible, and runs at exactly 90% clear the floor.
    let alone = |failed| {
        let runs = (0..2).map(|i| (format!("run-{i}"), researcher_run(vec![(cheap, "mork.toml", Some((10, failed)))])));
        route(&runs.collect::<Histories>()).0
    };
    assert_eq!((alone(5), alone(1)), (2, 1));
}

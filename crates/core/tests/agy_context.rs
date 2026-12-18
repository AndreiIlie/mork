// fac-681, fac-629: agy standing-section holding across resumes, compaction/cut clearing, and effective context_cap.

// why: test code: a failed unwrap is the test failing, which 1.12.4 leaves to tests.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::{Sim, reply};
use mork_core::agents::{cache, turns};
use mork_core::decide::{Event, JobEnd, SessionSeen};
use mork_types::ask::AskKind;
use mork_types::config::{Cli, Effort};
use mork_types::state::AgentStatus;
use mork_types::{AgentKey, SessionId};
use serde_json::{Value, json};

const CARD: &str = "web-1";
const BUILDER: &str = "web-1/builder";
const AGY_ARGV: &[&str] = &["agy", "--model", "gemini-4-neon-high"];
const PLAN_TEXT: &str = "- where: src\n---\nThe full brief plan text.";

fn start_agy_card() -> Sim {
    let mut s = Sim::new();
    s.board(CARD, "web");
    let start = json!({"start": {"card": CARD, "difficulty": "3.5"}});
    s.operator(start).unwrap();
    s.operator(json!({"pick": {"agent": BUILDER, "cli":"agy", "model":"gemini-4-neon", "effort":"high"}})).unwrap();
    s.settle_actions();
    let clone = s.open_jobs(|p| matches!(p, mork_types::work::Purpose::Clone { .. }))[0].clone();
    s.end_job(&clone, json!({}));
    s.settle_actions();
    s
}

fn assert_has_all(prompt: &str, needles: &[&str]) {
    for needle in needles {
        assert!(prompt.contains(needle), "missing `{needle}` in:\n{prompt}");
    }
}

fn agy_session(thread: &str) -> SessionSeen {
    SessionSeen { started: true, thread: Some(thread.into()), answered: true, ..SessionSeen::default() }
}

fn run_agy_turn(s: &mut Sim, agent: &str, r: Value, session: SessionSeen) -> String {
    let (id, prompt) = s.turn_started_with_argv(agent, AGY_ARGV);
    s.apply(Event::JobEnded { id, end: JobEnd::Finished { reply: Ok(r), session } });
    prompt
}

fn recap_reply() -> Value {
    let mut r = reply("brief-ready", "The plan");
    r["hand"]["message"] = json!(PLAN_TEXT);
    r
}

fn approved_agy_card() -> Sim {
    let mut s = start_agy_card();
    s.outline_approved(CARD);
    run_agy_turn(&mut s, BUILDER, recap_reply(), agy_session("conv-1"));
    s.settle_actions();
    s
}

#[test]
fn checks_fix_starts_fresh_only_above_the_configured_percentage() {
    let mut s = approved_agy_card();
    s.built(CARD, "h1", "base1");
    s.checks(CARD, 1, &[json!({"file": "src/a.rs", "line": 1, "summary": "Bad value", "proof": "Mismatch"})]);
    s.state.board.get_mut(CARD).unwrap().description =
        "operator 01.01: Decision: Current rule.\noperator 01.01: Discarded discussion.\n\nCurrent card body.".into();
    let plan = |s: &Sim| turns::plan(&s.state, &AgentKey::new(BUILDER), s.ctx(), false).unwrap();
    for (percent, used, resume) in [
        (70, None, true),
        (70, Some(140_000), true),
        (0, Some(160_000), true),
        (80, Some(160_000), true),
        (80, Some(160_001), false),
    ] {
        s.config.mork.fresh_context_percent = percent;
        s.state.agents.get_mut(BUILDER).unwrap().context = used;
        assert_eq!(plan(&s).resume, resume, "{percent}% with {used:?} tokens");
    }
    s.config.mork.context_cap = 0;
    assert!(plan(&s).resume, "agy supplied usage but no window");
    s.config.mork.context_cap = 200_000;
    let (job, prompt) = s.turn_started_with_argv(BUILDER, AGY_ARGV);
    assert!(s.state.jobs[&job].opening);
    assert!(s.state.agents[BUILDER].session.is_none());
    assert_has_all(
        &prompt,
        &["Stage: build", "Current card body.", PLAN_TEXT, "Current rule.", "Bad value", "Mismatch"],
    );
    assert!(!prompt.contains("Discarded discussion."));
}

// fac-874: an agy builder at its checks fix, as each case below starts it.
fn agy_fix() -> Sim {
    let mut s = approved_agy_card();
    s.built(CARD, "h1", "base1");
    s.checks(CARD, 1, &[json!({"file": "src/a.rs", "line": 1, "summary": "Bad value", "proof": "Mismatch"})]);
    s
}

// A Claude builder at the same checks fix.
fn claude_fix() -> Sim {
    let mut s = Sim::new();
    s.through_brief(CARD, "web");
    s.operator(json!({"pick": {"agent": BUILDER, "cli": "claude", "model": "claude-opus-5-5", "effort": "high"}}))
        .unwrap();
    s.built(CARD, "h1", "base1");
    s.checks(CARD, 1, &[json!({"file": "src/a.rs", "line": 1, "summary": "Bad value", "proof": "Mismatch"})]);
    s
}

#[test]
fn a_fix_keeps_a_warm_session_and_starts_fresh_once_its_cache_is_cold() {
    for (mut s, cli, lifetime) in [(agy_fix(), Cli::Agy, cache::AGY_MS), (claude_fix(), Cli::Claude, cache::CLAUDE_MS)]
    {
        let resume = |s: &Sim| turns::plan(&s.state, &AgentKey::new(BUILDER), s.ctx(), false).unwrap().resume;
        assert_eq!(s.state.agents[BUILDER].choice.as_ref().map(|c| c.cli), Some(cli));
        let last = s.state.agents[BUILDER].last_turn_ms.unwrap();
        assert_eq!(cache::cold_at(&s.config, &s.state.agents[BUILDER]), Some(last + lifetime));
        s.now = last + lifetime - 1;
        assert!(resume(&s), "a warm {cli:?} session is kept");
        s.now = last + lifetime;
        assert!(!resume(&s), "a cold {cli:?} session starts fresh");
        s.now = last;
        s.state.agents.get_mut(BUILDER).unwrap().last_turn_ms = None;
        assert!(!resume(&s), "no recorded last turn counts as cold");
    }
}

#[test]
fn a_job_planned_to_resume_keeps_its_session_when_the_cache_expires_before_it_is_recorded() {
    let mut s = claude_fix();
    let last = s.state.agents[BUILDER].last_turn_ms.unwrap();
    let session = s.state.agents[BUILDER].session.clone();
    s.now = last + cache::CLAUDE_MS - 1;
    let (job, named, _) = s.turn_planned(BUILDER, &["x"]);
    assert!(!job.opening, "planned while warm, the turn resumes");
    s.now = last + cache::CLAUDE_MS;
    s.apply(Event::TurnPrepared { job: Box::new(job), session: named });
    let a = &s.state.agents[BUILDER];
    assert_eq!(a.session, session, "the recorded seat keeps the session its job resumes");
    assert!(a.fresh.is_none() && a.ran.turns > 0, "nothing of the resumed session was cleared");
}

#[test]
fn a_job_planned_fresh_starts_fresh_when_the_clock_reads_warm_at_recording() {
    let mut s = claude_fix();
    let last = s.state.agents[BUILDER].last_turn_ms.unwrap();
    s.now = last + cache::CLAUDE_MS;
    let (job, named, _) = s.turn_planned(BUILDER, &["x"]);
    assert!(job.opening, "planned once cold, the turn opens a new session");
    // `apply` moves the clock a second on: the recording reads it a millisecond before the expiry.
    s.now = last + cache::CLAUDE_MS - 1_001;
    s.apply(Event::TurnPrepared { job: Box::new(job), session: named.clone() });
    let a = &s.state.agents[BUILDER];
    assert!(!a.session_started && a.fresh.is_some(), "the recorded seat leaves the session its job leaves");
    assert_eq!(a.session.as_ref().map(|s| s.as_str()), named.as_deref(), "it takes the job's new session");
}

#[test]
fn a_codex_builder_starts_fresh_at_a_fix_past_the_percentage_of_its_effective_window() {
    let mut s = agy_fix();
    s.config.mork.context_cap = 400_000;
    let a = s.state.agents.get_mut(BUILDER).unwrap();
    let choice = a.choice.as_mut().unwrap();
    (choice.cli, choice.model) = (Cli::Codex, "gpt-6.2-sol".into());
    a.window = Some(("gpt-6.2-sol".into(), 422_222));
    for (used, resume) in [(280_000, true), (280_001, false)] {
        s.state.agents.get_mut(BUILDER).unwrap().context = Some(used);
        let plan = turns::plan(&s.state, &AgentKey::new(BUILDER), s.ctx(), false).unwrap();
        assert_eq!(plan.resume, resume, "{used} tokens");
    }
}

#[test]
fn compaction_survives_intervening_turns_until_the_join_request_is_taken() {
    let mut s = approved_agy_card();
    s.config.mork.fresh_context_percent = 0;
    run_agy_turn(
        &mut s,
        BUILDER,
        reply("working", "Building"),
        SessionSeen { compacted: true, ..agy_session("conv-1") },
    );
    s.answer_job(
        "checkout capture",
        |p| matches!(p, mork_types::work::Purpose::Bundle { .. }),
        json!({"branch": CARD, "head": null, "clean": true, "dirty": [], "bundle":false}),
    );
    s.operator(json!({"say": {"place": CARD, "text": "Continue."}})).unwrap();
    s.tip = "base2";
    let turn = run_agy_turn(&mut s, BUILDER, reply("built", "Built"), agy_session("conv-1"));
    assert!(turn.contains("# Current card specification") && !turn.contains("This session is fresh:"));
    s.take(CARD, "h1", "base1", &["src/a.rs"]);
    s.operator(json!({"say": {"place": CARD, "text": "Which files changed?"}})).unwrap();
    // The base's import into the clone holds the builder's turn until it settles.
    assert!(!s.owed(BUILDER), "the builder ran during the base's import");
    s.imported(CARD);
    assert_eq!(s.state.agents[BUILDER].session.as_deref(), Some("conv-1"));
    let resumed = run_agy_turn(&mut s, BUILDER, reply("working", "Joining"), agy_session("conv-2"));
    assert_has_all(&resumed, &["This session is fresh: it replaces session `conv-1`", PLAN_TEXT, "Join the base now"]);
    let agent = &s.state.agents[BUILDER];
    assert!(!agent.ran.compacted && agent.fix_or_join.is_none());
    assert_eq!(agent.session.as_deref(), Some("conv-2"));
}

#[test]
fn agy_holds_standing_sections_across_resumes_and_resends_after_compaction() {
    let mut s = start_agy_card();

    let first = run_agy_turn(
        &mut s,
        BUILDER,
        reply("working", "Ok"),
        SessionSeen { context: Some(50_000), ..agy_session("conv-1") },
    );
    assert!(first.contains("## Your asks"), "{first}");
    assert!(first.contains("Not reported yet in this session."), "{first}");
    assert!(!s.state.agents[BUILDER].held.is_empty());

    // Resumed agy turn omits unchanged standing sections and reports context against the cap.
    s.operator(json!({"say": {"place": CARD, "text": "Continue."}})).unwrap();
    let second = run_agy_turn(
        &mut s,
        BUILDER,
        reply("working", "Ok"),
        SessionSeen { context: Some(15_000), compacted: true, ..agy_session("conv-1") },
    );
    assert!(!second.contains("## Your asks"), "held section repeated:\n{second}");
    assert!(second.contains("50000 of 200000 tokens (25%), at your last turn's end."), "{second}");
    assert!(s.state.agents[BUILDER].held.is_empty(), "compaction must clear held sections");

    // After compaction, standing sections are sent again and context reflects the post-compaction size.
    s.operator(json!({"say": {"place": CARD, "text": "Next."}})).unwrap();
    let board = s.state.board.get_mut(CARD).unwrap();
    board.description = "operator 01.01: Withdrawn decision #1 - Obsolete.\noperator 01.01: Decision: Keep this rule.\noperator 01.01: Discussion only.\noperator 01.01: Decision: Obsolete.\n\nCurrent text.\n  Keep indentation.".into();
    let third = run_agy_turn(&mut s, BUILDER, reply("working", "Ok"), agy_session("conv-1"));
    let (prefix, _) = third.split_once("## Where web-1 stands").unwrap();
    assert!(prefix.starts_with("# Current card specification"));
    assert_has_all(
        prefix,
        &["The title of web-1", "Current text.\n  Keep indentation.", "web-1 is accepted", "Keep this rule."],
    );
    assert!(!prefix.contains("Discussion only") && !prefix.contains("Obsolete"));
    s.operator(json!({"say": {"place": CARD, "text": "Continue."}})).unwrap();
    let fourth = run_agy_turn(&mut s, BUILDER, reply("working", "Ok"), agy_session("conv-1"));
    assert!(!fourth.contains("# Current card specification"));
    assert!(third.contains("## Your asks"), "standing section missing after compaction:\n{third}");
    assert!(third.contains("15000 of 200000 tokens (7%), at your last turn's end."), "{third}");
}

#[test]
fn context_line_uses_the_effective_window_for_each_cli() {
    let mut s = Sim::new();
    s.through_brief(CARD, "web");
    let key = AgentKey::new(BUILDER);

    // Claude with 1M reported window uses the 200k cap, and falls back to 1M when cap is 0.
    s.operator(json!({"pick": {"agent": BUILDER, "cli": "claude", "model": "claude-opus-5-5", "effort": "high"}}))
        .unwrap();
    let a = s.state.agents.get_mut(BUILDER).unwrap();
    a.choice = Some(mork_types::state::Choice {
        cli: Cli::Claude,
        account: Some("live".into()),
        model: "claude-opus-5-5".into(),
        effort: Effort::High,
        by: "operator".into(),
    });
    a.pending = None;
    a.context = Some(150_000);
    a.window = Some(("claude-opus-5-5".into(), 1_000_000));
    a.owed = Some(mork_types::state::Owed::Wake);

    let claude_capped = turns::plan(&s.state, &key, s.ctx(), false).unwrap().prompt;
    assert!(claude_capped.contains("150000 of 200000 tokens (75%), at your last turn's end."), "{claude_capped}");

    s.config.mork.context_cap = 0;
    let claude_uncapped = turns::plan(&s.state, &key, s.ctx(), false).unwrap().prompt;
    assert!(claude_uncapped.contains("150000 of 1000000 tokens (15%), at your last turn's end."), "{claude_uncapped}");

    // agy ignores any stale Claude window: without cap prints tokens alone; with cap prints used of cap.
    let a = s.state.agents.get_mut(BUILDER).unwrap();
    a.choice.as_mut().unwrap().cli = Cli::Agy;
    a.choice.as_mut().unwrap().model = "gemini-4-neon".into();
    let agy_uncapped = turns::plan(&s.state, &key, s.ctx(), false).unwrap().prompt;
    assert!(agy_uncapped.contains("150000 tokens, at your last turn's end."), "{agy_uncapped}");

    s.config.mork.context_cap = 300_000;
    let agy_capped = turns::plan(&s.state, &key, s.ctx(), false).unwrap().prompt;
    assert!(agy_capped.contains("150000 of 300000 tokens (50%), at your last turn's end."), "{agy_capped}");

    let a = s.state.agents.get_mut(BUILDER).unwrap();
    a.choice.as_mut().unwrap().cli = Cli::Codex;
    a.choice.as_mut().unwrap().model = "gpt-6.2-sol".into();
    a.window = Some(("gpt-6.2-sol".into(), 272_000));
    let codex = turns::plan(&s.state, &key, s.ctx(), false).unwrap().prompt;
    assert!(codex.contains("150000 of 272000 tokens (55%), at your last turn's end."), "{codex}");

    s.config.mork.context_cap = 400_000;
    s.state.agents.get_mut(BUILDER).unwrap().window = Some(("gpt-6.2-sol".into(), 422_222));
    let codex_capped = turns::plan(&s.state, &key, s.ctx(), false).unwrap().prompt;
    assert!(codex_capped.contains("150000 of 400000 tokens (37%), at your last turn's end."), "{codex_capped}");
}

#[test]
fn builder_cut_resends_sections_through_retry_and_second_cut() {
    let mut s = approved_agy_card();
    // The session that planned the deliverable builds it, holding the plan it wrote; its writable end is captured
    // before the next turn (fac-964).
    let mut ask_reply = reply("working", "Question");
    ask_reply["hand"]["message"] = json!("Clarify one detail?");
    ask_reply["hand"]["ask"] = json!(true);
    run_agy_turn(&mut s, BUILDER, ask_reply, agy_session("conv-1"));
    s.take(CARD, "h0", "base1", &["src/a.rs"]);
    assert!(s.state.agents[BUILDER].held.contains_key("plan"));

    // The resumed turn omits held sections and plan; cutting it clears held while keeping session facts.
    s.operator(json!({"say": {"place": CARD, "text": "Proceed with the build."}})).unwrap();
    let (cut_id, cut_prompt) = s.turn_started_with_argv(BUILDER, AGY_ARGV);
    assert!(!cut_prompt.contains(PLAN_TEXT), "{cut_prompt}");
    s.apply(Event::JobEnded {
        id: cut_id,
        end: JobEnd::Cut { session: SessionSeen { tools: true, ..agy_session("conv-2") } },
    });
    s.take(CARD, "h1", "base1", &["src/a.rs"]);
    let b = &s.state.agents[BUILDER];
    assert!(b.held.is_empty() && b.session_started && b.ran.tools);
    assert_eq!(b.session, Some(SessionId::new("conv-2")));

    let expected = ["## Your asks", "## The specification", "## The reply"];
    let (retry_id, retry_prompt) = s.turn_started_with_argv(BUILDER, AGY_ARGV);
    assert_has_all(&retry_prompt, &["# Your standing sections, again"]);
    assert_has_all(&retry_prompt, &expected);

    // A second cut in a row leaves the seat Cut with held cleared; resuming it resends its sections again.
    s.apply(Event::JobEnded { id: retry_id, end: JobEnd::Cut { session: SessionSeen::default() } });
    s.take(CARD, "h2", "base1", &["src/a.rs"]);
    assert!(s.state.agents[BUILDER].status == AgentStatus::Cut && s.state.agents[BUILDER].held.is_empty());
    s.operator(json!({"resume": {"agent": BUILDER}})).unwrap();
    let after_second_cut = turns::plan(&s.state, &AgentKey::new(BUILDER), s.ctx(), false).unwrap();
    assert!(after_second_cut.resume);
    assert_has_all(&after_second_cut.prompt, &expected);
}

#[test]
fn session_seen_clears_held_only_when_compacted() {
    let mut s = start_agy_card();
    run_agy_turn(&mut s, BUILDER, reply("working", "Ok"), agy_session("conv-1"));
    assert!(!s.state.agents[BUILDER].held.is_empty());

    s.operator(json!({"say": {"place": CARD, "text": "Continue."}})).unwrap();
    let (id, _) = s.turn_started_with_argv(BUILDER, AGY_ARGV);

    // Non-compacted SessionSeen (emitted before a normal JobEnded) keeps held sections.
    s.apply(Event::SessionSeen {
        id: id.clone(),
        session: SessionSeen { started: true, thread: Some("conv-1".into()), ..SessionSeen::default() },
    });
    assert!(!s.state.agents[BUILDER].held.is_empty(), "non-compacted SessionSeen must keep held sections");

    // Compacted SessionSeen (even without started/thread, before Stopped) clears held sections.
    s.apply(Event::SessionSeen { id: id.clone(), session: SessionSeen { compacted: true, ..SessionSeen::default() } });
    s.apply(Event::JobEnded { id, end: JobEnd::Stopped });
    assert!(s.state.agents[BUILDER].held.is_empty(), "compacted SessionSeen must clear held sections");

    s.operator(json!({"say": {"place": CARD, "text": "Again."}})).unwrap();
    let next = turns::plan(&s.state, &AgentKey::new(BUILDER), s.ctx(), false).unwrap();
    assert!(next.prompt.contains("## Your asks"), "{}", next.prompt);
    assert!(next.prompt.contains("## The reply"), "{}", next.prompt);
}

// fac-861: the engine's words for a resume agy lost raise the session's error ask, offering `fresh`, which recovers it.
#[test]
fn a_lost_agy_conversation_offers_fresh_and_recovers_in_a_new_session() {
    let mut s = start_agy_card();
    let tokens = mork_types::cost::Tokens { input: 1_000, cache_read: 0, cache_write: 0, output: 100 };
    let totals = std::collections::BTreeMap::from([("conv-1".to_owned(), tokens)]);
    run_agy_turn(
        &mut s,
        BUILDER,
        reply("working", "Ok"),
        SessionSeen { token_totals: totals, ..agy_session("conv-1") },
    );
    let before = s.state.agents[BUILDER].token_totals.clone();

    s.operator(json!({"say": {"place": CARD, "text": "Continue."}})).unwrap();
    let (id, _) = s.turn_started_with_argv(BUILDER, AGY_ARGV);
    let lost = Err("agy found no conversation `conv-1`".to_owned());
    s.apply(Event::JobEnded { id, end: JobEnd::Finished { reply: lost, session: SessionSeen::default() } });
    let agent = &s.state.agents[BUILDER];
    assert_eq!((agent.session.as_deref(), &agent.token_totals), (Some("conv-1"), &before));

    let ask = s.state.asks.values().find(|a| a.open && a.kind == AskKind::Error).unwrap();
    assert!(ask.text.contains("can't find its session `conv-1`. `fresh` starts it a new session"), "{}", ask.text);
    let offers = mork_core::views::offers::answers_with(ask, |k| s.state.agents.get(k));
    assert!(offers.iter().any(|o| o.label == "fresh"), "{offers:?}");

    s.operator(json!({"fresh": {"agent": BUILDER}})).unwrap();
    s.operator(json!({"resume": {"agent": BUILDER}})).unwrap();
    let (job, prompt) = s.turn_started_with_argv(BUILDER, AGY_ARGV);
    assert!(s.state.jobs[&job].opening);
    assert!(prompt.contains("This session is fresh: it replaces session `conv-1`"), "{prompt}");
}

#[test]
fn gemini_helium_token_cost_and_benchmark_ladder() {
    use mork_types::config::{Effort, bench};

    assert_eq!(bench::benchmark("gemini-helium", Effort::Low), Some(25.11));
    assert_eq!(bench::benchmark("gemini-helium", Effort::Medium), Some(39.92));
    assert_eq!(bench::benchmark("gemini-helium", Effort::High), Some(49.81));
    assert_eq!(bench::benchmark("gemini-helium", Effort::Xhigh), Some(54.76));
    assert_eq!(bench::benchmark("gemini-helium", Effort::Max), None);

    let mut s = start_agy_card();
    s.operator(json!({"pick": {"agent": BUILDER, "cli": "agy", "model": "gemini-helium", "effort": "high"}})).unwrap();
    // 1M input ($1.50) + 2M cache_read ($0.15) + 1M cache_write ($0) + 1M output+thinking ($7.50) = $9.15 = 9_150_000 micros.
    let tokens =
        mork_types::cost::Tokens { input: 1_000_000, cache_read: 2_000_000, cache_write: 1_000_000, output: 1_000_000 };
    let totals = std::collections::BTreeMap::from([("conv-h".to_owned(), tokens)]);
    let session = SessionSeen {
        selection: Some(mork_types::cost::Selection {
            cli: Cli::Agy,
            model: "gemini-helium".into(),
            effort: Effort::High,
        }),
        token_totals: totals,
        ..agy_session("conv-h")
    };
    let argv = ["agy", "--model", "gemini-helium-high"];
    let (id, _) = s.turn_started_with_argv(BUILDER, &argv);
    s.apply(Event::JobEnded { id, end: JobEnd::Finished { reply: Ok(reply("working", "Ok")), session } });

    let cost = &s.journal.iter().rev().find(|(_, k, _, _)| k == "cost").unwrap().3;
    assert_eq!(cost["model"], "gemini-helium");
    assert_eq!(cost["delta"], 9_150_000);
}

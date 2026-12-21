// Core state transitions for retrying active agy turns once on the exact requested-entity 404 error.

// why: test code: a failed unwrap is the test failing.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::collections::BTreeMap;

use common::{Sim, reply};
use mork_core::agents::turns;
use mork_core::decide::{Event, JobEnd, SessionSeen};
use mork_types::AgentKey;
use mork_types::ask::AskKind;
use mork_types::config::{Cli, Effort};
use mork_types::cost::{Selection, Tokens};
use mork_types::state::{AgentStatus, Owed, Sender, Settlement};
use mork_types::work::Purpose;
use serde_json::json;

const CARD: &str = "web-1";
const BUILDER: &str = "web-1/builder";
const EXACT_404: &str = "NOT_FOUND (code 404): Requested entity was not found.";
const CUT_PREFIX: &str = "Your previous turn was cut off before it finished.";
const ENF_PREFIX: &str = "Your previous turn failed with `NOT_FOUND (code 404): Requested entity was not found.`";

fn agy_card(model: &str, effort: &str) -> Sim {
    let mut s = Sim::new();
    s.board(CARD, "web");
    s.operator(json!({"start": {"card": CARD, "difficulty": "3.5"}})).unwrap();
    s.operator(json!({"pick": {"agent": BUILDER, "cli": "agy", "model": model, "effort": effort}})).unwrap();
    s.settle_actions();
    let clone = s.open_jobs(|p| matches!(p, Purpose::Clone { .. }))[0].clone();
    s.end_job(&clone, json!({}));
    s.settle_actions();
    s
}

fn enf_session(started: bool, thread: Option<&str>, model: &str, effort: Effort) -> SessionSeen {
    let mut token_totals = BTreeMap::new();
    if let Some(t) = thread {
        token_totals.insert(t.into(), Tokens { input: 100, output: 50, cache_read: 0, cache_write: 0 });
    }
    SessionSeen {
        started,
        thread: thread.map(str::to_owned),
        entity_not_found: true,
        selection: Some(Selection { cli: Cli::Agy, model: model.into(), effort }),
        token_totals,
        tools: started,
        ..SessionSeen::default()
    }
}

fn error_asks(s: &Sim) -> usize {
    s.state.asks.values().filter(|a| a.open && a.kind == AskKind::Error && a.agent.as_deref() == Some(BUILDER)).count()
}

fn start_opening_or_next(s: &mut Sim, key: &str, argv: &[&str]) -> (mork_types::JobId, String) {
    let k = AgentKey::new(key);
    let (mut job, session, prompt) = s.turn_planned(key, argv);
    let plan = turns::plan(&s.state, &k, s.ctx(), false).unwrap();
    job.continues = plan.short.as_ref().and(plan.request.clone());
    job.opening = plan.corrects.is_none() && (!plan.resume || job.continues.is_some());
    let id = job.id.clone();
    s.apply(Event::TurnPrepared { job: Box::new(job), session });
    s.apply(Event::JobRunning { id: id.clone() });
    (id, prompt)
}

#[test]
fn fresh_before_init_and_after_init_retry_once_and_preserve_model_and_accounting() {
    // Before init: session_started stays false, retry starts fresh with note, no error ask.
    let mut s = agy_card("gemini-4-neon", "high");
    let argv = &["agy", "--model", "gemini-4-neon-high"];
    let (j1, p1) = start_opening_or_next(&mut s, BUILDER, argv);
    let seen_before = s.state.agents[BUILDER].seen;
    s.apply(Event::JobEnded {
        id: j1.clone(),
        end: JobEnd::Finished {
            reply: Err(EXACT_404.into()),
            session: enf_session(false, None, "gemini-4-neon", Effort::High),
        },
    });
    assert_eq!(s.state.jobs[&j1].settled, Some(Settlement::Failed { words: EXACT_404.into() }));
    assert_eq!(error_asks(&s), 0);
    let a = &s.state.agents[BUILDER];
    assert_eq!(a.status, AgentStatus::Idle);
    assert_eq!(a.cuts, 0);
    assert_eq!(a.ran.turns, 1);
    assert_eq!(a.seen, seen_before);
    assert_eq!(a.choice.as_ref().map(|c| c.model.as_str()), Some("gemini-4-neon"));
    assert!(matches!(
        &a.owed,
        Some(Owed::Retry { resume: false, retries: Some(r), entity_not_found_retried: true, prompt, .. })
            if r == &j1 && prompt.starts_with(ENF_PREFIX) && prompt.ends_with(&p1)
    ));
    let (j2, p2) = start_opening_or_next(&mut s, BUILDER, argv);
    assert_eq!(s.state.jobs[&j2].retry_of.as_ref(), Some(&j1));
    assert!(s.state.jobs[&j2].entity_not_found_retried);
    assert_eq!(p2.matches(ENF_PREFIX).count(), 1);
    assert!(p2.contains("Check completed steps before continuing"));

    // After init on the retry, success clears owed and records token totals.
    let ok = SessionSeen {
        started: true,
        thread: Some("conv-1".into()),
        answered: true,
        token_totals: [("conv-1".into(), Tokens { input: 200, output: 100, cache_read: 0, cache_write: 0 })].into(),
        selection: Some(Selection { cli: Cli::Agy, model: "gemini-4-neon".into(), effort: Effort::High }),
        ..SessionSeen::default()
    };
    s.apply(Event::JobEnded { id: j2, end: JobEnd::Finished { reply: Ok(reply("working", "Ok")), session: ok } });
    assert_eq!(s.state.agents[BUILDER].ran.turns, 2);
    assert_eq!(s.state.agents[BUILDER].token_totals["conv-1"].input, 200);

    // Fresh turn after init on another agy model keeps its conversation id and retries once.
    let mut s = agy_card("gemini-helium", "medium");
    let argv = &["agy", "--model", "gemini-helium-medium"];
    let (j1, p1) = start_opening_or_next(&mut s, BUILDER, argv);
    let orig_req = s.state.jobs[&j1].request_text().to_owned();
    s.apply(Event::JobEnded {
        id: j1.clone(),
        end: JobEnd::Finished {
            reply: Err(EXACT_404.into()),
            session: enf_session(true, Some("conv-h"), "gemini-helium", Effort::Medium),
        },
    });
    let a = &s.state.agents[BUILDER];
    assert_eq!(a.session.as_ref().map(|x| x.as_str()), Some("conv-h"));
    assert_eq!(a.choice.as_ref().map(|c| c.model.as_str()), Some("gemini-helium"));
    assert!(matches!(
        &a.owed,
        Some(Owed::Retry { resume: true, request: Some(req), retries: Some(r), entity_not_found_retried: true, prompt, .. })
            if req == &j1 && r == &j1 && prompt.starts_with(ENF_PREFIX) && prompt.ends_with(&p1)
    ));
    let (j2, _) = start_opening_or_next(&mut s, BUILDER, argv);
    assert_eq!(s.state.jobs[&j2].continues.as_ref(), Some(&j1));
    assert_eq!(s.state.jobs[&j2].retry_of.as_ref(), Some(&j1));
    assert_eq!(s.state.agents[BUILDER].last_prompt.as_deref(), Some(format!("{ENF_PREFIX} before finishing. Some steps may already have run. Check completed steps before continuing, and do not redo outward actions that already happened.\n\n{orig_req}").as_str()));
}

#[test]
fn repeated_failure_surfaces_error_and_manual_resume_or_new_turn_gets_fresh_allowance() {
    let mut s = agy_card("gemini-4-neon", "high");
    let argv = &["agy", "--model", "gemini-4-neon-high"];
    let (j1, _) = start_opening_or_next(&mut s, BUILDER, argv);
    let ok = SessionSeen { started: true, thread: Some("conv-1".into()), answered: true, ..SessionSeen::default() };
    s.apply(Event::JobEnded { id: j1, end: JobEnd::Finished { reply: Ok(reply("working", "Ready")), session: ok } });

    s.operator(json!({"say": {"place": CARD, "text": "Do task one."}})).unwrap();
    let (j2, _) = start_opening_or_next(&mut s, BUILDER, argv);
    let seen_cursor = s.state.jobs[&j2].seen;
    s.apply(Event::JobEnded {
        id: j2.clone(),
        end: JobEnd::Finished {
            reply: Err(EXACT_404.into()),
            session: enf_session(true, Some("conv-1"), "gemini-4-neon", Effort::High),
        },
    });
    assert_eq!(error_asks(&s), 0);
    let (j3, _) = start_opening_or_next(&mut s, BUILDER, argv);
    assert_eq!(s.state.jobs[&j3].seen, seen_cursor);
    assert_eq!(s.state.jobs[&j3].retry_of.as_ref(), Some(&j2));
    s.apply(Event::JobEnded {
        id: j3.clone(),
        end: JobEnd::Finished {
            reply: Err(EXACT_404.into()),
            session: enf_session(true, Some("conv-1"), "gemini-4-neon", Effort::High),
        },
    });
    assert_eq!(error_asks(&s), 1);
    assert!(matches!(s.state.agents[BUILDER].status, AgentStatus::Error { .. }));
    assert!(s.state.agents[BUILDER].owed.is_none());

    // Manual resume from Error starts a fresh Owed::Wake turn with a new retry allowance.
    s.operator(json!({"resume": {"agent": BUILDER}})).unwrap();
    assert!(matches!(s.state.agents[BUILDER].owed, Some(Owed::Wake)));
    let (j4, _) = start_opening_or_next(&mut s, BUILDER, argv);
    assert!(!s.state.jobs[&j4].entity_not_found_retried);
    assert_eq!(s.state.jobs[&j4].retry_of, None);
    s.apply(Event::JobEnded {
        id: j4.clone(),
        end: JobEnd::Finished {
            reply: Err(EXACT_404.into()),
            session: enf_session(true, Some("conv-1"), "gemini-4-neon", Effort::High),
        },
    });
    assert!(matches!(
        &s.state.agents[BUILDER].owed,
        Some(Owed::Retry { retries: Some(r), entity_not_found_retried: true, .. }) if r == &j4
    ));
    let (j5, _) = start_opening_or_next(&mut s, BUILDER, argv);
    let ok = SessionSeen { started: true, thread: Some("conv-1".into()), answered: true, ..SessionSeen::default() };
    s.apply(Event::JobEnded { id: j5, end: JobEnd::Finished { reply: Ok(reply("working", "Done")), session: ok } });

    // A genuinely new turn after success also gets its own retry allowance.
    s.operator(json!({"say": {"place": CARD, "text": "Do task two."}})).unwrap();
    let (j6, _) = start_opening_or_next(&mut s, BUILDER, argv);
    assert!(!s.state.jobs[&j6].entity_not_found_retried);
    s.apply(Event::JobEnded {
        id: j6.clone(),
        end: JobEnd::Finished {
            reply: Err(EXACT_404.into()),
            session: enf_session(true, Some("conv-1"), "gemini-4-neon", Effort::High),
        },
    });
    assert!(matches!(
        &s.state.agents[BUILDER].owed,
        Some(Owed::Retry { retries: Some(r), entity_not_found_retried: true, .. }) if r == &j6
    ));
}

#[test]
fn preserves_correction_context_missed_messages_and_precedence_rules() {
    let mut s = agy_card("gemini-4-neon", "high");
    let argv = &["agy", "--model", "gemini-4-neon-high"];
    let (j1, _) = start_opening_or_next(&mut s, BUILDER, argv);
    let ok = SessionSeen { started: true, thread: Some("conv-1".into()), answered: true, ..SessionSeen::default() };
    // Refuse reply to create a Correction turn.
    s.apply(Event::JobEnded { id: j1.clone(), end: JobEnd::Finished { reply: Ok(json!({"bad": true})), session: ok } });
    assert!(matches!(s.state.agents[BUILDER].owed, Some(Owed::Correction { .. })));

    let (j2, _) = start_opening_or_next(&mut s, BUILDER, argv);
    assert_eq!(s.state.jobs[&j2].corrects.as_ref(), Some(&j1));
    // Message delivered while correction runs becomes missed and sets wake_after on retry.
    s.operator(json!({"say": {"place": CARD, "text": "New message during turn."}})).unwrap();
    let missed_seq = s.state.messages_in(CARD).last().unwrap().seq;
    s.state.jobs.get_mut(&j2).unwrap().delivered.push(missed_seq);
    s.apply(Event::JobEnded {
        id: j2.clone(),
        end: JobEnd::Finished {
            reply: Err(EXACT_404.into()),
            session: enf_session(true, Some("conv-1"), "gemini-4-neon", Effort::High),
        },
    });
    let a = &s.state.agents[BUILDER];
    assert!(a.wake_after);
    assert!(a.missed.contains(&missed_seq));
    assert!(matches!(
        &a.owed,
        Some(Owed::Retry { corrects: Some(c), retries: Some(r), entity_not_found_retried: true, .. })
            if c == &j1 && r == &j2
    ));

    // Stopping and resuming a spent correction retry keeps entity_not_found_retried and retry_of.
    let (j3, _) = start_opening_or_next(&mut s, BUILDER, argv);
    assert_eq!(s.state.jobs[&j3].corrects.as_ref(), Some(&j1));
    s.operator(json!({"stop": {"agent": BUILDER}})).unwrap();
    s.apply(Event::JobEnded { id: j3.clone(), end: JobEnd::Stopped });
    s.operator(json!({"resume": {"agent": BUILDER}})).unwrap();
    assert!(matches!(
        &s.state.agents[BUILDER].owed,
        Some(Owed::Retry { corrects: None, retries: Some(r), entity_not_found_retried: true, .. }) if r == &j3
    ));
    let (j4, _) = start_opening_or_next(&mut s, BUILDER, argv);
    assert_eq!(s.state.jobs[&j4].retry_of.as_ref(), Some(&j3));
    assert!(s.state.jobs[&j4].entity_not_found_retried);
    s.apply(Event::JobEnded {
        id: j4,
        end: JobEnd::Finished {
            reply: Err(EXACT_404.into()),
            session: enf_session(true, Some("conv-1"), "gemini-4-neon", Effort::High),
        },
    });
    assert!(matches!(s.state.agents[BUILDER].status, AgentStatus::Error { .. }));
}

#[test]
fn credit_auth_limit_policy_stop_and_cut_keep_precedence_over_entity_not_found() {
    let argv = &["agy", "--model", "gemini-4-neon-high"];

    // credit_rejected wins and leaves entity_not_found_retried false.
    let mut s = agy_card("gemini-4-neon", "high");
    let (j1, _) = start_opening_or_next(&mut s, BUILDER, argv);
    let mut session = enf_session(true, Some("conv-1"), "gemini-4-neon", Effort::High);
    session.credit_rejected = Some(None);
    s.apply(Event::JobEnded { id: j1, end: JobEnd::Finished { reply: Err(EXACT_404.into()), session } });
    assert!(matches!(
        s.state.agents[BUILDER].owed,
        Some(Owed::Retry { entity_not_found_retried: false, retries: None, .. })
    ));

    // auth_expired wins when job carries a Claude account.
    let mut s = agy_card("gemini-4-neon", "high");
    let (j1, _) = start_opening_or_next(&mut s, BUILDER, argv);
    s.state.jobs.get_mut(&j1).unwrap().account = Some("max".into());
    let mut session = enf_session(true, Some("conv-1"), "gemini-4-neon", Effort::High);
    session.auth_expired = true;
    s.apply(Event::JobEnded { id: j1, end: JobEnd::Finished { reply: Err(EXACT_404.into()), session } });
    assert!(matches!(
        s.state.agents[BUILDER].owed,
        Some(Owed::Retry { entity_not_found_retried: false, retries: None, .. })
    ));

    // limit_reached wins and waits rather than retrying immediately.
    let mut s = agy_card("gemini-4-neon", "high");
    let (j1, _) = start_opening_or_next(&mut s, BUILDER, argv);
    let mut session = enf_session(true, Some("conv-1"), "gemini-4-neon", Effort::High);
    session.limit_reached = true;
    session.limit_reset = Some((s.now + 600_000) / 1000);
    s.apply(Event::JobEnded { id: j1, end: JobEnd::Finished { reply: Err(EXACT_404.into()), session } });
    assert!(matches!(s.state.agents[BUILDER].status, AgentStatus::Waiting { .. }));
    assert!(matches!(
        s.state.agents[BUILDER].owed,
        Some(Owed::Retry { entity_not_found_retried: false, retries: None, .. })
    ));

    // stop_requested wins even if a matching Finished event arrives.
    let mut s = agy_card("gemini-4-neon", "high");
    let (j1, _) = start_opening_or_next(&mut s, BUILDER, argv);
    s.operator(json!({"stop": {"agent": BUILDER}})).unwrap();
    let session = enf_session(true, Some("conv-1"), "gemini-4-neon", Effort::High);
    s.apply(Event::JobEnded { id: j1, end: JobEnd::Finished { reply: Err(EXACT_404.into()), session } });
    assert_eq!(s.state.agents[BUILDER].status, AgentStatus::Stopped);
    assert!(s.state.agents[BUILDER].owed.is_none());

    // JobEnd::Cut increments cuts and does not consume entity_not_found_retried.
    let mut s = agy_card("gemini-4-neon", "high");
    let (j1, _) = start_opening_or_next(&mut s, BUILDER, argv);
    let session = enf_session(true, Some("conv-1"), "gemini-4-neon", Effort::High);
    s.apply(Event::JobEnded { id: j1.clone(), end: JobEnd::Cut { session } });
    assert_eq!(s.state.agents[BUILDER].cuts, 1);
    assert!(matches!(
        &s.state.agents[BUILDER].owed,
        Some(Owed::Retry { entity_not_found_retried: false, retries: Some(r), .. }) if r == &j1
    ));

    // A child's policy_refused wins over entity_not_found.
    let mut s = agy_card("gemini-4-neon", "high");
    let (j0, _) = start_opening_or_next(&mut s, BUILDER, argv);
    let ok = SessionSeen { started: true, thread: Some("conv-b".into()), answered: true, ..SessionSeen::default() };
    s.apply(Event::JobEnded { id: j0, end: JobEnd::Finished { reply: Ok(reply("working", "Spawn")), session: ok } });
    s.cmd(
        Sender::Agent(AgentKey::new(BUILDER)),
        json!({"spawn": {"card": CARD, "role": "researcher", "task": "Check", "difficulty": "code=1.0"}}),
    )
    .unwrap();
    let child = format!("{CARD}/researcher-1");
    let (jc, _) = start_opening_or_next(&mut s, &child, argv);
    let mut session = enf_session(true, Some("conv-c"), "gemini-4-neon", Effort::High);
    session.policy_refused = true;
    s.apply(Event::JobEnded { id: jc, end: JobEnd::Finished { reply: Err(EXACT_404.into()), session } });
    assert!(matches!(s.state.agents[child.as_str()].status, AgentStatus::Error { .. }));
    assert!(s.state.agents[child.as_str()].refused_clis.contains(&Cli::Agy));
    assert!(s.state.agents[child.as_str()].owed.is_none());
}

#[test]
fn spent_flag_and_retry_chain_survive_intervening_retries_pause_stop_cut_and_no_note_stacking() {
    let mut s = agy_card("gemini-4-neon", "high");
    let argv = &["agy", "--model", "gemini-4-neon-high"];

    // Cut -> 404 -> limit -> auth -> credit -> pause/resume -> stop(settling)/resume -> second cut(Cut)/resume -> 404 error.
    let (j1, _) = start_opening_or_next(&mut s, BUILDER, argv);
    s.apply(Event::JobEnded {
        id: j1.clone(),
        end: JobEnd::Cut {
            session: SessionSeen { started: true, thread: Some("conv-1".into()), ..Default::default() },
        },
    });
    let (j2, p2) = start_opening_or_next(&mut s, BUILDER, argv);
    assert_eq!(p2.matches(CUT_PREFIX).count(), 1);
    assert_eq!(s.state.agents[BUILDER].cuts, 1);
    s.apply(Event::JobEnded {
        id: j2.clone(),
        end: JobEnd::Finished {
            reply: Err(EXACT_404.into()),
            session: enf_session(true, Some("conv-1"), "gemini-4-neon", Effort::High),
        },
    });
    assert_eq!(s.state.agents[BUILDER].cuts, 1, "entity-404 retry must keep cuts separate");
    let (j3, p3) = start_opening_or_next(&mut s, BUILDER, argv);
    assert_eq!(s.state.jobs[&j3].retry_of.as_ref(), Some(&j2));
    assert!(s.state.jobs[&j3].entity_not_found_retried);
    assert_eq!(p3.matches(CUT_PREFIX).count(), 1);
    assert_eq!(p3.matches(ENF_PREFIX).count(), 1);

    // Intervening limit retry preserves spent flag and retry_of linkage.
    let limit = SessionSeen {
        started: true,
        limit_reached: true,
        limit_reset: Some((s.now + 60_000) / 1000),
        ..Default::default()
    };
    s.apply(Event::JobEnded {
        id: j3.clone(),
        end: JobEnd::Finished { reply: Err("rate limit".into()), session: limit },
    });
    assert!(matches!(
        &s.state.agents[BUILDER].owed,
        Some(Owed::Retry { retries: Some(r), entity_not_found_retried: true, .. }) if r == &j3
    ));
    s.now += 120_000;
    let (j4, p4) = start_opening_or_next(&mut s, BUILDER, argv);
    assert_eq!(s.state.jobs[&j4].retry_of.as_ref(), Some(&j3));
    assert!(s.state.jobs[&j4].entity_not_found_retried);
    assert_eq!(p4.matches(CUT_PREFIX).count(), 1);
    assert_eq!(p4.matches(ENF_PREFIX).count(), 1);

    // Intervening auth_expired retry preserves spent flag and retry_of linkage.
    s.state.jobs.get_mut(&j4).unwrap().account = Some("max".into());
    let auth = SessionSeen { started: true, auth_expired: true, ..Default::default() };
    s.apply(Event::JobEnded { id: j4.clone(), end: JobEnd::Finished { reply: Err("auth".into()), session: auth } });
    assert!(matches!(
        &s.state.agents[BUILDER].owed,
        Some(Owed::Retry { retries: Some(r), entity_not_found_retried: true, .. }) if r == &j4
    ));
    s.state.agents.get_mut(BUILDER).unwrap().status = AgentStatus::Idle;
    s.state.agents.get_mut(BUILDER).unwrap().not_before = None;
    let (j5, _) = start_opening_or_next(&mut s, BUILDER, argv);
    assert_eq!(s.state.jobs[&j5].retry_of.as_ref(), Some(&j4));
    assert!(s.state.jobs[&j5].entity_not_found_retried);

    // Intervening credit_rejected retry preserves spent flag and retry_of linkage.
    let credit = SessionSeen { started: true, credit_rejected: Some(None), ..Default::default() };
    s.apply(Event::JobEnded {
        id: j5.clone(),
        end: JobEnd::Finished { reply: Err("credits".into()), session: credit },
    });
    assert!(matches!(
        &s.state.agents[BUILDER].owed,
        Some(Owed::Retry { retries: Some(r), entity_not_found_retried: true, .. }) if r == &j5
    ));

    // Pause while waiting and resume leaves Owed::Retry intact.
    s.state.agents.get_mut(BUILDER).unwrap().paused = true;
    s.operator(json!({"resume": {"agent": BUILDER}})).unwrap();
    assert!(matches!(
        &s.state.agents[BUILDER].owed,
        Some(Owed::Retry { retries: Some(r), entity_not_found_retried: true, .. }) if r == &j5
    ));

    // Stop and resume while still settling preserves spent flag and retry_of linkage.
    let (j6, _) = start_opening_or_next(&mut s, BUILDER, argv);
    assert_eq!(s.state.jobs[&j6].retry_of.as_ref(), Some(&j5));
    s.operator(json!({"stop": {"agent": BUILDER}})).unwrap();
    s.operator(json!({"resume": {"agent": BUILDER}})).unwrap();
    assert!(matches!(
        &s.state.agents[BUILDER].owed,
        Some(Owed::Retry { retries: Some(r), entity_not_found_retried: true, prompt, .. })
            if r == &j6 && prompt.matches(CUT_PREFIX).count() == 1
    ));
    s.apply(Event::JobEnded { id: j6.clone(), end: JobEnd::Stopped });
    let (j7, p7) = start_opening_or_next(&mut s, BUILDER, argv);
    assert_eq!(s.state.jobs[&j7].retry_of.as_ref(), Some(&j6));
    assert!(s.state.jobs[&j7].entity_not_found_retried);
    assert_eq!(p7.matches(CUT_PREFIX).count(), 1);

    // Resuming from AgentStatus::Cut preserves spent flag, retry_of linkage, and single CUT_NOTE.
    s.state.agents.get_mut(BUILDER).unwrap().cuts = 1;
    s.apply(Event::JobEnded { id: j7.clone(), end: JobEnd::Cut { session: SessionSeen::default() } });
    assert_eq!(s.state.agents[BUILDER].status, AgentStatus::Cut);
    s.operator(json!({"resume": {"agent": BUILDER}})).unwrap();
    let (j8, p8) = start_opening_or_next(&mut s, BUILDER, argv);
    assert_eq!(s.state.jobs[&j8].retry_of.as_ref(), Some(&j7));
    assert!(s.state.jobs[&j8].entity_not_found_retried);
    assert_eq!(p8.matches(CUT_PREFIX).count(), 1);

    // Another exact 404 surfaces Error with no loop.
    s.apply(Event::JobEnded {
        id: j8,
        end: JobEnd::Finished {
            reply: Err(EXACT_404.into()),
            session: enf_session(true, Some("conv-1"), "gemini-4-neon", Effort::High),
        },
    });
    assert!(matches!(s.state.agents[BUILDER].status, AgentStatus::Error { .. }));
    assert_eq!(error_asks(&s), 1);
    assert!(s.state.agents[BUILDER].owed.is_none());
}

#[test]
fn closing_lesson_turn_is_excluded_from_entity_not_found_retry() {
    let mut s = agy_card("gemini-4-neon", "high");
    let argv = &["agy", "--model", "gemini-4-neon-high"];
    let (j1, _) = start_opening_or_next(&mut s, BUILDER, argv);
    let ok =
        SessionSeen { started: true, thread: Some("conv-1".into()), answered: true, tools: true, ..Default::default() };
    s.apply(Event::JobEnded { id: j1, end: JobEnd::Finished { reply: Ok(reply("working", "Done")), session: ok } });
    let a = s.state.agents.get_mut(BUILDER).unwrap();
    a.ran.turns = 3;
    a.ran.tools = true;
    a.last_turn_ms = Some(s.now);
    s.operator(json!({"close": {"card": CARD, "why": "test close"}})).unwrap();
    loop {
        s.settle_actions();
        let bundles = s.open_jobs(|p| matches!(p, Purpose::Bundle { .. }));
        for id in &bundles {
            s.end_job(id, json!({}));
        }
        let takes: Vec<_> =
            s.pending().into_iter().filter(|a| matches!(a.what, mork_types::action::ActionWhat::Take { .. })).collect();
        for a in &takes {
            s.returned(&a.id, Ok(json!({})));
        }
        if bundles.is_empty() && takes.is_empty() {
            break;
        }
    }
    assert!(matches!(s.state.agents[BUILDER].owed, Some(Owed::Lesson)));
    let (closing_job, _) = start_opening_or_next(&mut s, BUILDER, argv);
    s.apply(Event::JobEnded {
        id: closing_job.clone(),
        end: JobEnd::Finished {
            reply: Err(EXACT_404.into()),
            session: enf_session(true, Some("conv-1"), "gemini-4-neon", Effort::High),
        },
    });
    assert_eq!(s.state.jobs[&closing_job].settled, Some(Settlement::Failed { words: EXACT_404.into() }));
    assert!(!s.state.agents.contains_key(BUILDER), "closing turn must end without retrying");
}

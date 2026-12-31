//! A turn's end, applied once (2.4): its job settled, its reply checked and applied, a cut retried, a failure raised or
//! waiting on its limit, and the wake a request during it is owed.

use mork_types::ask::{AskKind, Color};
use mork_types::reply::Outcome;
use mork_types::state::{Agent, AgentStatus, Job, JobStatus, Owed, Settlement};
use mork_types::{JobId, SessionId};
use serde_json::{Value, json};

use super::turns::SessionSeen;
use crate::decide::{Ctx, Decision, JobEnd};
use crate::post::Poster;
use crate::reviews::registry;
use crate::state::{Change, State};

mod delivered;
pub(crate) use delivered::{give_back, owed_correction};
use delivered::{missed, settle_read, took};

pub(crate) fn settle(job: &Job, how: Settlement, now: i64) -> Change {
    let mut j = job.clone();
    j.status = JobStatus::Settled;
    j.settled = Some(how);
    j.settled_ms = Some(now);
    Change::PutJob(Box::new(j))
}

/// The job ended: settle it, once, with what follows (2.4.1, 2.4.4). A job of no agent's turn
/// is the pipeline's.
pub fn ended(state: &State, id: &JobId, end: &JobEnd, ctx: Ctx<'_>) -> Decision {
    let Some(job) = state.jobs.get(id) else { return Decision::default() };
    if job.settled.is_some() {
        return Decision::default(); // applied once: never a second time
    }
    if job.purpose.is_some() {
        return crate::decide::jobs::job_ended(state, job, end, ctx);
    }
    let Some(agent) = state.agents.get(&job.owner).filter(|_| !job.detached) else {
        return settle_detached(state, job, end, ctx);
    };
    let mut p = Poster::for_ctx(state, ctx);
    p.other.extend(super::credits::rejected(state, job, end, ctx));
    p.ending = Some(job.id.clone());
    let mut a = agent.clone();
    let mut woken = matches!(a.owed, Some(Owed::Wake)) || a.wake_after;
    end_session(&mut a, end, job);
    stream_told(&mut p, &mut a, job, end);
    // A recorded stop wins (1.4.6.2).
    let end = if job.stop_requested { &JobEnd::Stopped } else { end };
    if touched_model(&a, end) {
        a.last_turn_ms = Some(ctx.now);
    }
    if let Some(how) = apart(&mut p, &a, job, end, ctx) {
        let mut d = Decision { changes: vec![settle(job, how, ctx.now)], ..Decision::default() };
        p.finish(&mut d);
        return d;
    }
    // Counted before its reply ends anything, so a seat its own turn retires has it (fac-176).
    a.ran.turns = a.ran.turns.saturating_add(1);
    let job = job.clone();
    took(&mut a, &job, end);
    let how = match end {
        JobEnd::Stopped => crate::messages::interrupts::stopped(&mut a, &job),
        JobEnd::Cut { lost, .. } => cut(&mut p, &mut a, &job, lost.as_deref()),
        JobEnd::Failed { words } => failed_or_waits(&mut p, &mut a, &job, words, &SessionSeen::default(), ctx),
        JobEnd::Finished { reply: Err(words), session, .. } => {
            failed_or_waits(&mut p, &mut a, &job, words, session, ctx)
        }
        JobEnd::Finished { reply: Ok(reply), folders, .. } => {
            match apply_reply(&mut p, &mut a, &job, (reply, folders), ctx) {
                Ok(dropped) => {
                    woken &= !dropped;
                    Settlement::Applied
                }
                Err(words) => failed(&mut p, &mut a, &words),
            }
        }
    };
    let gone = super::closing::unearned(&mut a);
    let woken = missed(p.state, &mut a, &job, &how) || woken || a.wake_after;
    let woken = woken && !covered_wake(&p, &mut a);
    wake_after(&mut a, woken);
    after_turn(&mut p, &mut a, &job);
    p.journal("job.settled", None, json!({"job": id.as_str(), "how": how}));
    p.put_agent(a.clone());
    if gone {
        super::closing::removed(&mut p, &a);
    }
    let mut d = Decision { changes: vec![settle_read(&mut p, &a, job, how)], ..Decision::default() };
    p.finish(&mut d);
    d
}

// What the turn's stream said of its cost, and whether some of the stream is missing.
fn stream_told(p: &mut Poster<'_>, a: &mut Agent, job: &Job, end: &JobEnd) {
    if let Some(c) = super::costs::of_end(a, end, job, p.now) {
        let card = crate::messages::places::card_of(p.state, &a.place);
        p.journal("cost", card.as_ref().map(|c| c.as_str()), c);
    }
    if let JobEnd::Finished { session, .. } = end
        && session.output_lost
    {
        p.journal("turn.output-lost", None, json!({"job": job.id.as_str(), "agent": a.key.as_str()}));
    }
}

// What follows a settled turn, whatever its end.
fn after_turn(p: &mut Poster<'_>, a: &mut Agent, job: &Job) {
    super::closing::still_owed(p.state, a);
    super::fresh::turn_ended(p, a);
    crate::lifecycle::rebrief::ended_stale(p, a, job);
    super::checkout::settled(p, job);
    crate::container::settled(p, a);
}

// A detached brief turn's cut still clears its live seat's held sections (fac-629).
fn settle_detached(state: &State, job: &Job, end: &JobEnd, ctx: Ctx<'_>) -> Decision {
    let how = if job.stop_requested { Settlement::Stopped } else { Settlement::Cut };
    let mut changes = vec![settle(job, how, ctx.now)];
    changes.extend(super::credits::rejected(state, job, end, ctx));
    if let JobEnd::Cut { session, .. } = end
        && let Some(mut a) = state.agents.get(&job.owner).filter(|a| session.compacted || !a.held.is_empty()).cloned()
    {
        if session.compacted {
            super::prompt::held::compacted(&mut a);
        } else {
            super::prompt::held::cut(&mut a);
        }
        changes.push(Change::PutAgent(a));
    }
    Decision { changes, ..Decision::default() }
}

// The closing turn has its own reply (fac-287).
fn apart(p: &mut Poster<'_>, a: &Agent, job: &Job, end: &JobEnd, ctx: Ctx<'_>) -> Option<Settlement> {
    super::closing::asked(a).then(|| super::closing::ended(p, a.clone(), job, end, ctx))
}

// Only a turn that reached the model refreshed the session's prompt cache (fac-670).
fn touched_model(a: &Agent, end: &JobEnd) -> bool {
    if !a.session_started {
        return false;
    }
    match end {
        JobEnd::Finished { reply: Ok(_), .. } | JobEnd::Cut { .. } | JobEnd::Stopped => true,
        JobEnd::Finished { reply: Err(_), session, .. } => session.answered || session.tools,
        JobEnd::Failed { .. } => false,
    }
}

fn covered_wake(p: &Poster<'_>, a: &mut Agent) -> bool {
    super::children::covered_by_verdict(p, a)
}

fn failed_or_waits(
    p: &mut Poster<'_>,
    a: &mut Agent,
    job: &Job,
    words: &str,
    session: &SessionSeen,
    ctx: Ctx<'_>,
) -> Settlement {
    if let Some(expired) = &session.expired {
        return super::expiry::ended(p, a, job, expired);
    }
    // Run again, it would go on under the account that replaced its own.
    if crate::container_login::final_error(job, session) {
        return failed(p, a, words);
    }
    if session.credit_rejected.is_some() {
        return retry_immediately(p, a, job, words, false);
    }
    // A sandboxed turn uses Docker's sign-in, not its pool's host login.
    if session.auth_expired && job.spec.sandbox.is_none() {
        let pool = job
            .account
            .as_deref()
            .map(|acc| super::pools::mark_auth_expired(p, ctx, acc, job.auth_stamp.as_deref()))
            .or_else(|| {
                (launched_cli(a, session) == Some(mork_types::config::Cli::Vibe))
                    .then(|| (!super::vibe_quota::auth_ok(ctx.vibe_status)).then(|| "vibe".into()))
            });
        if let Some(pool) = pool {
            wait_for_auth(p, a, job, pool, ctx);
            return Settlement::Failed { words: words.to_owned() };
        }
    }
    // A stored limit alone cannot explain a turn that reported a policy refusal.
    if !session.limit_reached
        && let Some(cli) = refusing_cli(a, session)
    {
        in_error(a, words);
        super::children::refused(p, a, cli, words, ctx);
        return Settlement::Failed { words: words.to_owned() };
    }
    if let Some(until) = super::usage::limit_reset(p.state, a, session, ctx) {
        wait_for_limit(p, a, job, until, session, ctx);
        return Settlement::Failed { words: words.to_owned() };
    }
    if session.entity_not_found && !job.entity_not_found_retried {
        return retry_immediately(p, a, job, words, true);
    }
    failed(p, a, words)
}

fn launched_cli(a: &Agent, session: &SessionSeen) -> Option<mork_types::config::Cli> {
    session.selection.as_ref().map(|s| s.cli).or_else(|| a.choice.as_ref().map(|c| c.cli))
}

fn retry_immediately(p: &mut Poster<'_>, a: &mut Agent, job: &Job, words: &str, entity_not_found: bool) -> Settlement {
    a.owed = Some(retry_of(p.state, a, job, false, entity_not_found));
    (a.status, a.not_before) = (AgentStatus::Idle, None);
    Settlement::Failed { words: words.to_owned() }
}

// A child's policy refusal goes to its parent, never to an error ask (fac-827): the CLI its turn launched on.
fn refusing_cli(a: &Agent, session: &SessionSeen) -> Option<mork_types::config::Cli> {
    launched_cli(a, session).filter(|_| session.policy_refused && super::children::is_child(a))
}

fn in_error(a: &mut Agent, words: &str) {
    a.status = AgentStatus::Error { words: words.to_owned() };
    super::turns::rewind_news(a);
}

fn wait_for_auth(p: &mut Poster<'_>, a: &mut Agent, job: &Job, pool: Option<String>, ctx: Ctx<'_>) {
    a.owed = Some(retry_of(p.state, a, job, false, false));
    let moved = pool.as_deref().is_none_or(|pool| {
        super::models::turn_elsewhere(p.state, a, ctx, pool) || super::choice::after_limit(p, a, ctx, true)
    });
    match pool {
        Some(pool) if a.retiring.is_some() || !moved => super::pools::wait_for_sign_in(a, pool, ctx.now),
        _ => (a.status, a.not_before) = (AgentStatus::Idle, None),
    }
}

// Its news is given back so a message retries it (1.4.10.1, 4.13.3).
fn failed(p: &mut Poster<'_>, a: &mut Agent, words: &str) -> Settlement {
    in_error(a, words);
    if let Some(card) = crate::messages::places::card_of(p.state, &a.place) {
        let text = if super::fresh::session_missing(words) {
            super::fresh::missing(a)
        } else {
            format!("{} is in error: {}", a.key, words.lines().next().unwrap_or(""))
        };
        let mut r = crate::messages::asks::Raise::new(card.as_str(), AskKind::Error, Color::Red, text);
        r.agent = Some(a.key.clone());
        crate::messages::asks::raise(p, r);
    }
    Settlement::Failed { words: words.to_owned() }
}

fn end_session(a: &mut Agent, end: &JobEnd, job: &Job) {
    match end {
        JobEnd::Finished { session, .. } => note_session(a, session, job),
        JobEnd::Cut { session, .. } => {
            note_session(a, session, job);
            super::prompt::held::cut(a);
        }
        JobEnd::Failed { .. } | JobEnd::Stopped => {}
    }
}

pub(super) fn note_session(a: &mut Agent, s: &SessionSeen, job: &Job) {
    a.session_started |= s.started;
    a.ran.tools |= s.tools;
    if let Some(t) = &s.thread {
        a.session = Some(SessionId::new(t.clone()));
    }
    if s.started {
        super::fresh::started(a);
    }
    super::prompt::held::seen(a, job, s);
}

// A request during the turn is never lost: it wakes the agent now, or after the correction, retry or closing turn it owes.
// A turn in error (a correction failed, or refused again) leaves it owed as a wake: no further correction (M2.4).
fn wake_after(a: &mut Agent, woken: bool) {
    match (&a.owed, &a.status) {
        (Some(Owed::Wake), _) => a.wake_after = false,
        (Some(_), _) => a.wake_after = woken,
        (None, AgentStatus::Idle | AgentStatus::Error { .. }) if woken => {
            // As a request arriving now would (`Poster::wake`): the error is answered by it.
            a.status = AgentStatus::Idle;
            a.cuts = 0;
            a.owed = Some(Owed::Wake);
            a.wake_after = false;
        }
        (None, AgentStatus::Working { .. }) if woken => {
            a.owed = Some(Owed::Wake);
            a.wake_after = false;
        }
        // Held until `resume`, whose replay ends before the news.
        (None, AgentStatus::Cut | AgentStatus::Stopped) => a.wake_after = woken,
        (None, _) => a.wake_after = false,
    }
}

// `reported`: the turn's own stream told the limit, not only a stored reading.
fn wait_for_limit(p: &mut Poster<'_>, a: &mut Agent, job: &Job, until: i64, session: &SessionSeen, ctx: Ctx<'_>) {
    a.owed = Some(retry_of(p.state, a, job, false, false));
    let hit = session
        .rejected_pool
        .clone()
        .or_else(|| a.choice.as_ref().map(|c| super::pools::pool(c.cli, &c.model, c.account.as_deref())));
    let moved = |p: &mut Poster<'_>, a: &mut Agent| {
        hit.as_deref().is_some_and(|pool| super::models::turn_elsewhere(p.state, a, ctx, pool))
            || super::choice::after_limit(p, a, ctx, session.limit_reached)
    };
    if a.retiring.is_none() && moved(p, a) {
        a.status = AgentStatus::Idle;
        a.not_before = None;
        return;
    }
    super::usage::wait(a, session, until, ctx);
}

// A retry keeps its turn's head and news (M4.2) and what it corrected, and runs its request again: an opening one's
// first try's, named, its cut note kept once any try was cut (fac-626); a correction its own prompt.
fn retry_of(state: &State, a: &Agent, job: &Job, cut: bool, entity_not_found: bool) -> Owed {
    let request = job.corrects.is_none().then(|| super::turns::request_of(state, job));
    let opening = request.filter(|r| r.opening);
    let (had_cut, had_enf, _) = super::turns::retry_notes(job.request_text());
    let cut = cut || (opening.is_some() && had_cut);
    let entity_not_found = entity_not_found || (opening.is_some() && had_enf);
    let entity_not_found_retried = entity_not_found || job.entity_not_found_retried;
    let prompt = request.unwrap_or(job).request_text();
    Owed::Retry {
        prompt: super::turns::noted(prompt, cut, entity_not_found),
        resume: a.session_started,
        corrects: job.corrects.clone(),
        head: job.head.clone(),
        seen: job.seen,
        request: opening.map(|r| r.id.clone()),
        retries: (cut || entity_not_found_retried).then(|| job.id.clone()),
        entity_not_found_retried,
    }
}

// A cut turn is retried once, on its own, unless paused; a second cut in a row, or the first loss in a sandbox or
// container, raises a `cut` ask and runs nothing more (1.4.6.4).
fn cut(p: &mut Poster<'_>, a: &mut Agent, job: &Job, lost: Option<&str>) -> Settlement {
    a.cuts += 1;
    if lost.is_some() || job.spec.is_boxed() || a.cuts >= 2 {
        a.status = AgentStatus::Cut;
        a.owed = None;
        let place = crate::messages::places::card_of(p.state, &a.place).map_or(a.place.to_string(), |c| c.to_string());
        let text = match lost {
            Some(what) => {
                p.journal("turn.lost", Some(place.as_str()), json!({"job": job.id.as_str(), "what": what}));
                let new = crate::container::anew(p, a);
                format!("{}'s turn was lost: {what}. Nothing more runs until `resume --agent {}`.{new}", a.key, a.key)
            }
            None if a.cuts < 2 => format!("{}'s turn was cut; nothing more runs until it is resumed.", a.key),
            None => format!("{}'s turn was cut twice in a row; nothing more runs until it is resumed.", a.key),
        };
        let mut r = crate::messages::asks::Raise::new(&place, AskKind::Cut, Color::Red, text);
        r.agent = Some(a.key.clone());
        crate::messages::asks::raise(p, r);
    } else {
        a.status = AgentStatus::Idle;
        a.owed = Some(retry_of(p.state, a, job, true, false));
    }
    Settlement::Cut
}

// Validation precedes publication so only the accepted reply can wake another seat.
fn apply_reply(
    p: &mut Poster<'_>,
    a: &mut Agent,
    job: &Job,
    (reply, folders): (&Value, &[registry::Folder]),
    ctx: Ctx<'_>,
) -> Result<bool, String> {
    let state = p.state;
    let who =
        crate::messages::places::Who { key: a.key.clone(), seat: a.seat.clone(), role: a.role, place: a.place.clone() };
    let read = super::reply::read(reply);
    let brought = registry::checked(p, &who, job, read.as_ref().ok(), folders);
    let checked = read.and_then(|mut r| {
        if let Ok(Some(b)) = &brought {
            b.fill(&mut r);
        }
        super::reply::check(a.role, &r, job)?;
        crate::messages::images::reply_allowed(job, &r)?;
        let routes = crate::messages::replies::routes(state, &who, &r);
        crate::lifecycle::replies::check_outcome(p, &who, &r, job, a, &routes)?;
        let sent = crate::lifecycle::submission::fields(p, &who, &r, job)?;
        Ok((r, routes, sent))
    });
    let checked = registry::together(checked, brought);
    let resent = match &checked {
        Ok(((r, _, _), _)) => confirmation(p, a, job, &who, r, ctx),
        _ => None,
    };
    match checked {
        Err(reason) => refuse(p, a, job, job.corrects.is_none().then_some(&job.id), reason),
        Ok(_) if let Some(why) = resent => refuse(p, a, job, Some(job.corrects.as_ref().unwrap_or(&job.id)), why),
        Ok(((r, routes, sent), brought)) => {
            (a.confirm_empty_review, a.confirm_outward) = (None, None);
            if let Some(b) = brought {
                b.record(p);
            }
            if !super::closing::running(p, &a.key) {
                a.status = AgentStatus::Idle;
            }
            a.cuts = 0;
            p.put_agent(a.clone());
            let gate = crate::lifecycle::replies::raises_gate(p, &who, &r);
            let round = super::children::job_round(p, &who, job);
            crate::messages::replies::apply(p, &who, &r, &routes, (gate, round));
            sync_reply_wakes(p, a, job);
            p.put_agent(a.clone());
            crate::lifecycle::replies::carried_on(p, &who, &r);
            crate::lifecycle::replies::outcome(p, &who, &r, job, sent, ctx);
            if let Some(after) = p.agent(&a.key) {
                *a = after;
            }
            a.replied = Some(r.outcome);
            let mut dropped = r.outcome == Outcome::ReportReady && super::children::report_submitted(p, a);
            dropped |= r.outcome == Outcome::Built && super::children::build_answered(p, a);
            Ok(dropped)
        }
    }
}

// A reviewer's empty failure, or a PR verdict the outward check would refuse, goes back once: its correction stands.
fn confirmation(
    p: &Poster<'_>,
    a: &mut Agent,
    job: &Job,
    who: &crate::messages::places::Who,
    r: &mork_types::reply::Reply,
    ctx: Ctx<'_>,
) -> Option<String> {
    let of = job.corrects.as_ref().unwrap_or(&job.id);
    if let Some(why) = super::children::unconfirmed(p, a, (who, job), r) {
        a.confirm_empty_review = Some(of.clone());
        return Some(why.to_owned());
    }
    if job.corrects.is_some() && job.corrects == a.confirm_outward {
        return None;
    }
    let hits = crate::reviews::reword::verdict_hits(p, who, r, ctx)?;
    a.confirm_outward = Some(of.clone());
    Some(hits)
}

// Syncs self-wakes posted by this reply and promotes pending child wakes before `held::hold` runs (M2.7, fac-277).
fn sync_reply_wakes(p: &Poster<'_>, a: &mut Agent, job: &Job) {
    let woken = p.agent(&a.key);
    a.wake_after |= woken.as_ref().is_some_and(|x| matches!(x.owed, Some(Owed::Wake)));
    a.report_round = woken.as_ref().and_then(|x| x.report_round);
    a.completion_wake = woken.as_ref().is_some_and(|x| x.completion_wake);
    a.build_wake = woken.is_some_and(|x| x.build_wake);
    let missed = job.delivered.iter().any(|s| !a.taken.contains(s));
    if super::children::is_child(a) && a.retiring.is_none() && a.owed.is_none() && (a.wake_after || missed) {
        a.owed = Some(Owed::Wake);
        a.wake_after = false;
    }
}

fn refuse(
    p: &mut Poster<'_>,
    a: &mut Agent,
    job: &Job,
    corrects: Option<&JobId>,
    reason: String,
) -> Result<bool, String> {
    p.journal("reply.refused", None, json!({"job": job.id.as_str(), "reason": reason}));
    let Some(of) = corrects else { return Err(format!("reply refused twice: {reason}")) };
    a.status = AgentStatus::Idle;
    a.owed = Some(Owed::Correction { of: of.clone(), reason });
    Ok(false)
}

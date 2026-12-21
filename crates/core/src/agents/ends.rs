//! A turn's end, applied once (2.4): its job settled, its reply checked and applied, a cut retried, a failure raised or
//! waiting on its limit, and the wake a request during it is owed.

use mork_types::ask::{AskKind, Color};
use mork_types::reply::{Outcome, Role};
use mork_types::state::{Agent, AgentStatus, Job, JobStatus, MessageKind, Owed, Sender, Settlement};
use mork_types::{JobId, SessionId};
use serde_json::{Value, json};

use super::turns::SessionSeen;
use crate::decide::{Ctx, Decision, JobEnd};
use crate::post::Poster;
use crate::state::{Change, State};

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
    if let Some(c) = super::costs::of_end(&mut a, end, job, ctx.now) {
        let card = crate::messages::places::card_of(state, &a.place);
        p.journal("cost", card.as_ref().map(|c| c.as_str()), c);
    }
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
        JobEnd::Cut { .. } => cut(&mut p, &mut a, &job),
        JobEnd::Failed { words } => failed_or_waits(&mut p, &mut a, &job, words, &SessionSeen::default(), ctx),
        JobEnd::Finished { reply: Err(words), session } => failed_or_waits(&mut p, &mut a, &job, words, session, ctx),
        JobEnd::Finished { reply: Ok(reply), .. } => match apply_reply(&mut p, &mut a, &job, reply, ctx) {
            Ok(dropped) => {
                woken &= !dropped;
                Settlement::Applied
            }
            Err(words) => failed(&mut p, &mut a, &words),
        },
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

// What follows a settled turn, whatever its end.
fn after_turn(p: &mut Poster<'_>, a: &mut Agent, job: &Job) {
    super::closing::still_owed(p.state, a);
    super::fresh::turn_ended(p, a);
    crate::lifecycle::rebrief::ended_stale(p.state, a, job);
    super::checkout::settled(p, job);
}

// A detached brief turn's cut still clears its live seat's held sections (fac-629).
fn settle_detached(state: &State, job: &Job, end: &JobEnd, ctx: Ctx<'_>) -> Decision {
    let how = if job.stop_requested { Settlement::Stopped } else { Settlement::Cut };
    let mut changes = vec![settle(job, how, ctx.now)];
    changes.extend(super::credits::rejected(state, job, end, ctx));
    if let JobEnd::Cut { session } = end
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
        JobEnd::Finished { reply: Err(_), session } => session.answered || session.tools,
        JobEnd::Failed { .. } => false,
    }
}

fn covered_wake(p: &Poster<'_>, a: &mut Agent) -> bool {
    super::children::covered_by_verdict(p, a)
}

// A refused reply's receipts stay provisional until its correction applies: cancelling that correction must
// never leave a message read in the chat after its news got it back (fac-406).
fn settle_read(p: &mut Poster<'_>, a: &Agent, mut job: Job, how: Settlement) -> Change {
    if let Some(of) = &job.corrects
        && owed_correction(a).as_ref() != Some(of)
        && let Some(refused) = p.state.jobs.get(of).filter(|j| j.read.is_some())
    {
        let mut j = refused.clone();
        j.read = Some(j.delivered.iter().filter(|s| a.taken.contains(s)).copied().collect());
        p.other.push(Change::PutJob(Box::new(j)));
    }
    job.read = Some(if owed_correction(a).as_ref() == Some(&job.id) {
        Vec::new()
    } else {
        job.delivered.iter().filter(|s| a.taken.contains(s)).copied().collect()
    });
    settle(&job, how, p.now)
}

// The messages delivered into a turn that its finished reply read (fac-389): known before the reply applies, so
// what it decides counts them as read.
fn took(a: &mut Agent, job: &Job, end: &JobEnd) {
    let JobEnd::Finished { reply: Ok(_), session } = end else { return };
    a.taken.extend(job.delivered.iter().filter(|s| session.taken.contains(s)));
}

// Unless its reply applied, none was; one not read wakes its agent, whose news says the turn may have read it.
fn missed(state: &State, a: &mut Agent, job: &Job, how: &Settlement) -> bool {
    if *how != Settlement::Applied {
        a.taken.retain(|s| !job.delivered.contains(s));
        if let Some(of) = job.corrects.as_ref().filter(|of| owed_correction(a).as_ref() != Some(*of)) {
            give_back(state, a, of);
        }
    }
    let missed: Vec<u64> = job.delivered.iter().filter(|s| !a.taken.contains(s)).copied().collect();
    if missed.is_empty() {
        return false;
    }
    a.missed.extend(&missed);
    // Its wake is no longer only reports, a completion or the build request, which a verdict or a step drops.
    a.report_round = None;
    a.completion_wake = false;
    a.build_wake = false;
    true
}

// A refused reply's turn read what it took, which stays taken only while a correction of it is owed: one that won't
// run gives it back to its agent's news, as a message its session may have read (fac-389).
pub(crate) fn give_back(state: &State, a: &mut Agent, of: &JobId) -> bool {
    let Some(refused) = state.jobs.get(of) else { return false };
    let back: Vec<u64> = refused.delivered.iter().filter(|s| a.taken.contains(s)).copied().collect();
    a.taken.retain(|s| !back.contains(s));
    a.missed.extend(&back);
    !back.is_empty()
}

pub(crate) fn owed_correction(a: &Agent) -> Option<JobId> {
    let Some(Owed::Correction { of, .. } | Owed::Retry { corrects: Some(of), .. }) = &a.owed else { return None };
    Some(of.clone())
}

fn failed_or_waits(
    p: &mut Poster<'_>,
    a: &mut Agent,
    job: &Job,
    words: &str,
    session: &SessionSeen,
    ctx: Ctx<'_>,
) -> Settlement {
    if session.credit_rejected.is_some() {
        return retry_immediately(p, a, job, words, false);
    }
    if session.auth_expired {
        let pool = job
            .account
            .as_deref()
            .map(|acc| super::pools::mark_auth_expired(p, ctx, acc, job.auth_stamp.as_deref()))
            .or_else(|| (launched_cli(a, session) == Some(mork_types::config::Cli::Vibe)).then(|| Some("vibe".into())));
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
        JobEnd::Cut { session } => {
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
        (Some(Owed::Survey | Owed::Lesson | Owed::Retry { .. } | Owed::Correction { .. }), _) => a.wake_after = woken,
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

// A cut turn is retried once, on its own, unless paused; a second cut in a row raises a
// `cut` ask and runs nothing more (1.4.6.4).
fn cut(p: &mut Poster<'_>, a: &mut Agent, job: &Job) -> Settlement {
    a.cuts += 1;
    if a.cuts >= 2 {
        a.status = AgentStatus::Cut;
        a.owed = None;
        let place = crate::messages::places::card_of(p.state, &a.place).map_or(a.place.to_string(), |c| c.to_string());
        let mut r = crate::messages::asks::Raise::new(
            &place,
            AskKind::Cut,
            Color::Red,
            format!("{}'s turn was cut twice in a row; nothing more runs until it is resumed.", a.key),
        );
        r.agent = Some(a.key.clone());
        crate::messages::asks::raise(p, r);
    } else {
        a.status = AgentStatus::Idle;
        a.owed = Some(retry_of(p.state, a, job, true, false));
    }
    Settlement::Cut
}

// Validation precedes publication so only the accepted reply can wake another seat.
fn apply_reply(p: &mut Poster<'_>, a: &mut Agent, job: &Job, reply: &Value, ctx: Ctx<'_>) -> Result<bool, String> {
    let state = p.state;
    let who =
        crate::messages::places::Who { key: a.key.clone(), seat: a.seat.clone(), role: a.role, place: a.place.clone() };
    let checked = if a.role == Role::Echo {
        super::reply::check_echo(reply).map(Accepted::Echo)
    } else {
        super::reply::check(a.role, reply, job).and_then(|r| {
            crate::messages::images::reply_allowed(job, &r)?;
            let routes = crate::messages::replies::routes(state, &who, &r, ctx);
            crate::lifecycle::replies::check_outcome(p, &who, &r, job, a, &routes)?;
            let sent = crate::lifecycle::submission::fields(p, &who, &r, job)?;
            Ok(Accepted::Reply(Box::new(r), routes, sent))
        })
    };
    let resent = match &checked {
        Ok(Accepted::Reply(r, _, _)) => confirmation(p, a, job, &who, r, ctx),
        _ => None,
    };
    match checked {
        Err(reason) => refuse(p, a, job, job.corrects.is_none().then_some(&job.id), reason),
        Ok(_) if let Some(why) = resent => refuse(p, a, job, Some(job.corrects.as_ref().unwrap_or(&job.id)), why),
        Ok(accepted) => {
            (a.confirm_empty_review, a.confirm_outward) = (None, None);
            if !super::closing::running(p, &a.key) {
                a.status = AgentStatus::Idle;
            }
            a.cuts = 0;
            let mut dropped = false;
            match accepted {
                Accepted::Echo(text) => {
                    p.post(&a.place, Sender::Agent(a.key.clone()), None, MessageKind::Update, "", &text);
                }
                Accepted::Reply(r, routes, sent) => {
                    p.put_agent(a.clone());
                    let gate = crate::lifecycle::replies::raises_gate(p, &who, &r);
                    let round = super::children::job_round(p, &who, job);
                    crate::messages::replies::apply(p, &who, &r, &routes, (gate, round), ctx);
                    sync_reply_wakes(p, a, job);
                    p.put_agent(a.clone());
                    crate::lifecycle::replies::carried_on(p, &who, &r);
                    crate::lifecycle::replies::outcome(p, &who, &r, job, sent, ctx);
                    if let Some(after) = p.agent(&a.key) {
                        *a = after;
                    }
                    a.replied = Some(r.outcome);
                    dropped = r.outcome == Outcome::ReportReady && super::children::report_submitted(p, a);
                    dropped |= r.outcome == Outcome::Built && super::children::build_answered(p, a);
                }
            }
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
    if super::children::needs_confirmation(a, job, r) {
        a.confirm_empty_review = Some(of.clone());
        return Some(super::children::EMPTY_REVIEW.to_owned());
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

enum Accepted {
    Echo(String),
    Reply(Box<mork_types::reply::Reply>, Vec<crate::messages::places::Route>, crate::lifecycle::submission::Submission),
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

//! A superseded round's work retired before its checkout is replaced (fac-999): what served that round alone stops
//! or is dropped, and whatever also serves anything else goes on.

use mork_types::ask::AskKind;
use mork_types::card::{Card, Mode};
use mork_types::reply::Role;
use mork_types::review::{Round, Verdict};
use mork_types::state::{Agent, AgentStatus, Job, Message, MessageKind, Owed, Sender};
use mork_types::{AgentKey, CardId};

use crate::messages::asks;
use crate::messages::places::{self, Who};
use crate::post::Poster;
use crate::state::{Change, State};

fn superseded(card: &Card, n: u32) -> bool {
    card.review.as_ref().is_some_and(|r| r.rounds.iter().any(|x| x.n == n && x.verdict == Some(Verdict::Superseded)))
}

fn card_part(key: &AgentKey) -> &str {
    key.as_str().split('/').next().unwrap_or_default()
}

fn turn_of<'a>(state: &'a State, key: &AgentKey) -> Option<&'a Job> {
    state.jobs.values().find(|j| &j.owner == key && j.purpose.is_none() && j.settled.is_none())
}

/// Whether a message served only a review round since superseded: no news gives it.
pub(crate) fn stale(state: &State, m: &Message) -> bool {
    m.round.is_some_and(|n| {
        places::card_of(state, &m.place).and_then(|c| state.cards.get(&c)).is_some_and(|c| superseded(c, n))
    })
}

/// The latest round asked before `job`'s news on the commit it was asked about.
pub(crate) fn given<'a>(card: &'a Card, job: &Job) -> Option<&'a Round> {
    let (seen, head) = (job.seen?, job.head.as_ref()?);
    card.review.as_ref()?.rounds.iter().rev().find(|x| x.asked.is_some_and(|a| a < seen) && &x.commit == head)
}

/// The superseded round `job` was given, if it was given one.
pub(crate) fn given_superseded(card: &Card, job: &Job) -> Option<u32> {
    given(card, job).filter(|r| r.verdict == Some(Verdict::Superseded)).map(|r| r.n)
}

// The round a turn serves: every request it was given serves a round, and this is the latest. One that serves none
// makes the turn mixed, whose work outlives any round.
fn serves(state: &State, a: &Agent, job: &Job) -> Option<u32> {
    let seen = job.seen?;
    let refused = job.corrects.as_ref().and_then(|of| state.jobs.get(of));
    let delivered = |seq: &u64| job.delivered.contains(seq) || refused.is_some_and(|j| j.delivered.contains(seq));
    let news = |seq: &u64| (a.seen_before..seen).contains(seq) && !a.taken.contains(seq);
    state
        .messages_in(&a.place)
        .filter(|m| m.kind == MessageKind::Request && (news(&m.seq) || delivered(&m.seq)))
        .try_fold(None, |latest: Option<u32>, m| m.round.map(|n| latest.max(Some(n))))
        .flatten()
}

/// The round a request posted now by a review card's seat to one of its card serves alone, as its turn does.
pub(crate) fn mark(state: &State, place: &str, from: &Sender, kind: MessageKind) -> Option<u32> {
    let Sender::Agent(key) = from else { return None };
    if kind != MessageKind::Request {
        return None;
    }
    let id = places::card_of(state, place).filter(|c| c.as_str() == card_part(key))?;
    state.cards.get(&id).filter(|c| c.mode == Mode::Review)?;
    serves(state, state.agents.get(key)?, turn_of(state, key)?)
}

/// Marks the request this decision posted last as serving round `n` alone.
pub(crate) fn mark_last(p: &mut Poster<'_>, n: u32) {
    if let Some(m) = p.last_message() {
        m.round = Some(n);
    }
}

/// Why `from`'s turn may not task a seat in `role` on `card`: the round it was given is superseded.
pub(crate) fn fenced(state: &State, from: &Sender, card: &CardId, role: Role) -> Option<String> {
    let Sender::Agent(key) = from else { return None };
    let job = turn_of(state, key).filter(|_| card.as_str() == card_part(key))?;
    if let Some(n) = job.superseded {
        return Some(format!("review round {n} is superseded and this turn is stopping: it tasks nobody"));
    }
    let foreman = key == &crate::messages::requests::agent_of(card, Role::Foreman).key;
    let n = given_superseded(state.cards.get(card)?, job).filter(|_| foreman && role == Role::Reviewer)?;
    Some(format!("review round {n} is superseded: task a reviewer once the next round is asked"))
}

/// `fenced`, for a message to a seat.
pub(crate) fn fenced_to(state: &State, from: &Sender, to: &Who) -> Option<String> {
    fenced(state, from, &places::card_of(state, &to.place)?, to.role)
}

/// Retires what served only round `n` of a review card, just superseded: its room foreman's, reviewers' and
/// researchers' turns, wakes, replays, held reports and failures. Their sessions stay.
pub(super) fn retire(p: &mut Poster<'_>, id: &CardId, n: u32) {
    let foreman = crate::messages::requests::agent_of(id, Role::Foreman).key;
    for key in super::gate::agents_of(p, id) {
        let Some(mut a) = p.agent(&key).filter(|a| a.retiring.is_none()) else { continue };
        if key != foreman && !crate::agents::children::is_child(&a) {
            continue;
        }
        let running = turn_of(p.state, &key).cloned();
        if running.as_ref().is_some_and(|j| p.ending.as_ref() == Some(&j.id)) {
            continue;
        }
        let last = running.clone().or_else(|| crate::agents::seats::last_job(p.state, &key).cloned());
        let only = last.filter(|j| serves(p.state, &a, j) == Some(n));
        drop_queued(p.state, &mut a, n, running.as_ref(), only.is_some());
        if let Some(job) = only {
            // One whose container is gone still waits for the `resume` that its ask names.
            if !crate::container::gone(p.state, &a) {
                asks::close_of_agent(p, &key, &[AskKind::Error, AskKind::Cut, AskKind::Blocked]);
            }
            forget(&mut a);
            if running.is_some() {
                stop(p, job, n);
            } else {
                settle(p, &mut a, job, n);
            }
        }
        p.put_agent(a);
    }
}

// A wake or replay goes when nothing but the round asked for it; an unrelated request behind it keeps its turn.
fn drop_queued(state: &State, a: &mut Agent, n: u32, running: Option<&Job>, only: bool) {
    let unread: Vec<&Message> = state
        .messages_in(&a.place)
        .filter(|m| m.kind == MessageKind::Request && m.seq >= a.seen && !a.taken.contains(&m.seq))
        .filter(|m| !running.is_some_and(|j| j.delivered.contains(&m.seq)) && !stale(state, m))
        .collect();
    let obsolete = unread.iter().any(|m| m.round == Some(n));
    let other = unread.iter().any(|m| m.round != Some(n));
    let woken = matches!(a.owed, Some(Owed::Wake)) || a.wake_after;
    // A cut seat's `resume` would replay its turn, as an owed retry does.
    let replayed = matches!(a.owed, Some(Owed::Retry { .. } | Owed::Continue { .. } | Owed::Correction { .. }))
        || matches!(a.status, AgentStatus::Cut);
    let replays = only && replayed;
    if replays {
        a.owed = None;
    }
    if !other && (obsolete || replays) {
        crate::agents::children::drop_wake(a);
        a.held_reports = None;
    } else if replays && woken {
        a.owed = Some(Owed::Wake);
        a.wake_after = false;
    }
}

/// Clears what a seat keeps of a turn that is never replayed; its session and its choices stay.
pub(crate) fn forget(a: &mut Agent) {
    (a.last_prompt, a.not_before, a.cuts) = (None, None, 0);
    (a.confirm_empty_review, a.confirm_outward) = (None, None);
}

// A turn `say --delivery now` interrupted already goes on with that message alone.
fn stop(p: &mut Poster<'_>, mut job: Job, n: u32) {
    if job.stop_requested && job.interrupted {
        return;
    }
    job.superseded = Some(n);
    if job.stop_requested {
        p.other.push(Change::PutJob(Box::new(job)));
    } else {
        crate::lifecycle::stops::stop_job(p, job);
    }
}

// A paused seat keeps its status, which a message lifts with its pause, a cut one's becoming stopped for that; its job
// says a resume replays nothing.
fn settle(p: &mut Poster<'_>, a: &mut Agent, mut job: Job, n: u32) {
    if !a.paused {
        a.status = AgentStatus::Idle;
    } else if a.status != AgentStatus::Idle {
        if matches!(a.status, AgentStatus::Cut) {
            a.status = AgentStatus::Stopped;
        }
        job.superseded = Some(n);
        p.other.push(Change::PutJob(Box::new(job)));
    }
}

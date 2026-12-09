use mork_types::state::{Agent, AgentStatus, PoolWait, Sender};
use mork_types::usage::{PoolReset, ResetEntry, ResetSource};
use serde_json::json;

use crate::decide::{Ctx, Decision};
use crate::post::Poster;
use crate::state::{Change, State};

fn entry<'a>(state: &'a State, pool: &str, source: ResetSource, now: i64) -> Option<&'a ResetEntry> {
    state.pool_resets.get(&(pool.to_owned(), source)).filter(|e| e.at_ms > now)
}

/// The manual prediction in force on this pool at the given instant.
pub fn manual(state: &State, pool: &str, now: i64) -> Option<i64> {
    entry(state, pool, ResetSource::Manual, now).map(|e| e.at_ms)
}

/// The feed's announced reset in force on this pool at the given instant (fac-843).
pub fn feed<'a>(state: &'a State, pool: &str, now: i64) -> Option<&'a ResetEntry> {
    entry(state, pool, ResetSource::Feed, now)
}

/// The earliest prediction in force on this pool at the given instant, whichever source gave it.
pub fn predicted(state: &State, pool: &str, now: i64) -> Option<i64> {
    [ResetSource::Manual, ResetSource::Feed]
        .into_iter()
        .filter_map(|s| entry(state, pool, s, now))
        .map(|e| e.at_ms)
        .min()
}

/// The pool the announced resets feed predicts (fac-843).
pub const FEED_POOL: &str = "codex";

/// The first upcoming deadline supplied by either the provider or the prediction.
pub fn effective(reported: Option<i64>, predicted: Option<i64>, now: i64) -> Option<i64> {
    reported.into_iter().chain(predicted).filter(|at| *at > now).min()
}

/// Whether the pool takes an early reset: Codex's, or a signed-in Claude account's (`claude <id>`); agy's never.
pub fn supported(pool: &str) -> bool {
    pool == "codex" || pool.starts_with("claude ")
}

pub(super) fn command(state: &State, from: &Sender, pool: &str, timestamp: &str, ctx: Ctx<'_>) -> Decision {
    let now = ctx.now;
    if !supported(pool) {
        return Decision::refused("early resets are supported only for Claude and Codex pools");
    }
    let at = if timestamp == "clear" {
        None
    } else {
        let Some(at) = timestamp_ms(timestamp) else {
            return Decision::invalid("use a future RFC 3339 timestamp with Z or an explicit offset, or clear");
        };
        if at <= now {
            return Decision::refused("the early reset must be in the future");
        }
        Some(at)
    };
    let reset = PoolReset { pool: pool.to_owned(), source: ResetSource::Manual, at_ms: at, note: None, url: None };
    let mut d = Decision::ok(json!({"pool.reset": &reset}));
    d.journal("pool.reset", None, json!({"pool":pool, "source":reset.source, "at_ms":at, "from":from}));
    let mut p = Poster::for_ctx(state, ctx);
    expire(&mut p);
    p.other.push(Change::PoolReset(reset));
    p.finish(&mut d);
    d
}

// The scheduler can quote the pool at its deadline before Tick has consumed its pending prediction.
pub(super) fn claude_cutoff(state: &State, pool: &str, now: i64) -> Option<i64> {
    let account = pool.strip_prefix("claude ")?;
    let due = state.pool_resets.get(&(pool.to_owned(), ResetSource::Manual)).filter(|entry| entry.at_ms <= now);
    state.claude_reset_cutoffs.get(account).copied().max(due.map(|entry| entry.at_ms))
}

// Only a seat that was already waiting on this pool can advance its own retry time.
fn retry_at<'a>(state: &State, a: &'a Agent, now: i64) -> Option<(&'a str, i64)> {
    let AgentStatus::Waiting { pool: Some(wait), .. } = &a.status else { return None };
    let pending = state.pool_resets.iter().filter(|((pool, _), _)| *pool == wait.pool).map(|(_, e)| e.at_ms);
    let at = wait.retry_ms.max(pending.filter(|at| wait.since_ms < *at && *at <= now).max())?;
    Some((&wait.pool, at))
}

pub(super) fn retry(
    state: &State,
    a: &Agent,
    ctx: Ctx<'_>,
    cli: mork_types::config::Cli,
    account: Option<&str>,
    model: &str,
) -> Option<i64> {
    let (pool, at) = retry_at(state, a, ctx.now)?;
    (pool == super::pools::pool(cli, model, account)).then_some(at)
}

// A retry counts only on the pool the seat's own next turn would run on, as the scheduler reads it.
pub(super) fn seat_retry(state: &State, a: &Agent, ctx: Ctx<'_>) -> Option<i64> {
    let c = super::models::turn_pair(state, a, ctx)?;
    retry(state, a, ctx, c.cli, c.account.as_deref(), &c.model)
}

pub(crate) fn expire(p: &mut Poster<'_>) {
    for ((pool, source), entry) in &p.state.pool_resets {
        let at = &entry.at_ms;
        if *at > p.now {
            continue;
        }
        let waiting = |a: &Agent| {
            matches!(&a.status, AgentStatus::Waiting { pool: Some(w), .. }
            if &w.pool == pool && w.since_ms < *at)
        };
        for mut a in p.agents_where(waiting) {
            if let AgentStatus::Waiting { pool: Some(PoolWait { retry_ms, .. }), .. } = &mut a.status {
                *retry_ms = (*retry_ms).max(Some(*at));
            }
            p.put_agent(a);
        }
        if *source == ResetSource::Manual
            && let Some(account) = pool.strip_prefix("claude ")
            && p.state.claude_reset_cutoffs.get(account).is_none_or(|saved| saved < at)
        {
            p.other.push(Change::PutClaudeResetCutoff { account: account.to_owned(), at_ms: *at });
        }
        p.other.push(Change::PoolReset(cleared(pool, *source)));
    }
}

fn cleared(pool: &str, source: ResetSource) -> PoolReset {
    PoolReset { pool: pool.to_owned(), source, at_ms: None, note: None, url: None }
}

fn journal_feed(d: &mut Decision, r: &PoolReset) {
    let (source, from) = (r.source, Sender::Engine);
    let data = json!({"pool": r.pool, "source": source, "at_ms": r.at_ms, "note": r.note, "url": r.url, "from": from});
    d.journal("pool.reset", None, data);
}

/// The feed's latest read of `pool`: its announced reset ahead, or none. Only a change is applied and journaled.
pub(crate) fn feed_seen(state: &State, pool: &str, seen: Option<&ResetEntry>, ctx: Ctx<'_>) -> Decision {
    let mut d = Decision::default();
    let mut p = Poster::for_ctx(state, ctx);
    feed_sync(&mut p, &mut d, pool, seen.filter(|e| e.at_ms > ctx.now));
    p.finish(&mut d);
    d
}

// A passed deadline counts as none: Tick expires it, and an equal read changes nothing.
fn feed_sync(p: &mut Poster<'_>, d: &mut Decision, pool: &str, seen: Option<&ResetEntry>) {
    if feed(p.state, pool, p.now) == seen {
        return;
    }
    let (at_ms, note, url) = seen.map_or((None, None, None), |e| (Some(e.at_ms), e.note.clone(), e.url.clone()));
    let reset = PoolReset { pool: pool.to_owned(), source: ResetSource::Feed, at_ms, note, url };
    journal_feed(d, &reset);
    expire(p);
    p.other.push(Change::PoolReset(reset));
}

/// Drops the feed's entry on `pool` once the feed is turned off, journaling only one still ahead. An expired one is
/// dropped unused: no waiting seat retries on it.
pub(crate) fn feed_disable(p: &mut Poster<'_>, d: &mut Decision, pool: &str) {
    let Some(existing) = p.state.pool_resets.get(&(pool.to_owned(), ResetSource::Feed)) else { return };
    let reset = cleared(pool, ResetSource::Feed);
    if existing.at_ms > p.now {
        journal_feed(d, &reset);
    }
    p.other.push(Change::PoolReset(reset));
}

/// An RFC 3339 instant with its `T` separator and an explicit zone, in epoch milliseconds.
pub fn timestamp_ms(input: &str) -> Option<i64> {
    matches!(input.as_bytes().get(10), Some(b'T' | b't')).then(|| crate::state::names::rfc3339_ms(input))?
}

use mork_types::state::{Agent, AgentStatus, PoolWait, Sender};
use mork_types::usage::{PoolReset, ResetSource};
use serde_json::json;

use crate::decide::{Ctx, Decision};
use crate::post::Poster;
use crate::state::{Change, State};

/// The manual prediction in force on this pool at the given instant.
pub fn manual(state: &State, pool: &str, now: i64) -> Option<i64> {
    state.pool_resets.get(&(pool.to_owned(), ResetSource::Manual)).copied().filter(|at| *at > now)
}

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
    let reset = PoolReset { pool: pool.to_owned(), source: ResetSource::Manual, at_ms: at };
    let mut d = Decision::ok(json!({"pool.reset": &reset}));
    d.journal("pool.reset", None, json!({"pool":pool, "source":reset.source, "at_ms":at, "from":from}));
    let mut p = Poster::for_ctx(state, ctx);
    expire(&mut p);
    p.other.push(Change::PoolReset(reset));
    p.finish(&mut d);
    d
}

// A consumed prediction follows only the owed turn that encountered the limit before that deadline.
fn retry_at<'a>(state: &State, a: &'a Agent, now: i64) -> Option<(&'a str, i64)> {
    let AgentStatus::Waiting { pool: Some(wait), .. } = &a.status else { return None };
    let pending = state.pool_resets.get(&(wait.pool.clone(), ResetSource::Manual)).copied();
    let at = wait.retry_ms.max(pending.filter(|at| wait.since_ms < *at && *at <= now))?;
    Some((&wait.pool, at))
}

pub(super) fn retry(state: &State, a: &Agent, ctx: Ctx<'_>, cli: mork_types::config::Cli, model: &str) -> Option<i64> {
    let (pool, at) = retry_at(state, a, ctx.now)?;
    (pool == super::pools::pool(cli, model, ctx.claude_account)).then_some(at)
}

// A retry counts only on the pool the seat's own next turn would run on, as the scheduler reads it.
pub(super) fn seat_retry(state: &State, a: &Agent, ctx: Ctx<'_>) -> Option<i64> {
    let c = super::models::turn_pair(state, a, ctx)?;
    retry(state, a, ctx, c.cli, &c.model)
}

pub(crate) fn expire(p: &mut Poster<'_>) {
    for ((pool, source), at) in &p.state.pool_resets {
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
        p.other.push(Change::PoolReset(PoolReset { pool: pool.clone(), source: *source, at_ms: None }));
    }
}

fn timestamp_ms(input: &str) -> Option<i64> {
    matches!(input.as_bytes().get(10), Some(b'T' | b't')).then(|| crate::state::names::rfc3339_ms(input))?
}

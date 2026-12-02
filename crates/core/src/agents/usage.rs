//! Usage limits in the state (1.4.7.2): the latest value of each window, changed (and
//! journaled) when a read differs; fresh reads also retain when the window was last seen.

use mork_types::JobId;
use mork_types::config::{Cli, agy_bucket};
use mork_types::state::Agent;
use mork_types::usage::{LIMIT_WINDOW, Limit};
use serde_json::json;

use crate::decide::{Ctx, Decision, SessionSeen};
use crate::post::Poster;
use crate::state::{Change, State};

/// A pool's whole percentages of window elapsed and projected use at reset, at the reading's time.
/// None without a share, a known window, or a reading strictly inside that window.
pub fn pace(percent: Option<u32>, reset_ms: Option<i64>, length_ms: Option<i64>, seen_ms: i64) -> Option<(u32, u64)> {
    let length = length_ms?;
    let start = reset_ms?.checked_sub(length)?;
    let elapsed = u128::try_from(seen_ms.checked_sub(start)?).ok()?;
    let length = u128::try_from(length).ok()?;
    if elapsed == 0 || elapsed >= length {
        return None;
    }
    let gone = (elapsed * 100 + length / 2) / length;
    let end = (u128::from(percent?) * length + elapsed / 2) / elapsed;
    Some((u32::try_from(gone).ok()?, u64::try_from(end).ok()?))
}

/// `pace` over the window from the provider's start to the earlier of its reset and the predicted deadline.
pub fn pace_to(row: &Limit, prediction: Option<i64>) -> Option<(u32, u64)> {
    let length = mork_types::usage::length_ms(&row.window)?;
    let reported = row.reset_ms()?;
    let start = reported.checked_sub(length)?;
    let end = prediction.filter(|end| *end < reported).unwrap_or(reported);
    pace(row.percent, Some(end), Some(end.checked_sub(start)?), row.seen_ms)
}

/// A read of some windows: each that differs is put, with one journal line and a stream's position (1.4.7.2). A whole
/// read (Codex's) lifts a reached window it doesn't list; one newly reached is told to the operator (fac-119).
pub fn seen(state: &State, limits: &[Limit], at: Option<&(JobId, u64)>, whole: Option<Cli>, ctx: Ctx<'_>) -> Decision {
    let mut d = Decision::default();
    let fresh: Vec<Limit> = limits
        .iter()
        .filter(|l| state.limits.get(&l.key()).is_none_or(|old| l.seen_ms >= old.seen_ms))
        .map(|l| kept_reset(state, l, ctx.now))
        .collect();
    let limits = fresh.as_slice();
    let listed: Vec<String> = limits.iter().map(Limit::key).collect();
    let lifted: Vec<Limit> = state
        .limits
        .values()
        .filter(|l| Some(l.cli) == whole && l.reached && !listed.contains(&l.key()) && !stopped(l, ctx.now))
        .map(|l| Limit { reached: false, ..l.clone() })
        .collect();
    let changed: Vec<&Limit> = limits
        .iter()
        .filter(|l| state.limits.get(&l.key()).is_none_or(|old| !old.same_as(l)))
        .chain(lifted.iter())
        .collect();
    let moved = at.and_then(|(id, to)| state.jobs.get(id).filter(|j| j.limits_at < *to).map(|j| (j, *to)));
    let what: Vec<_> = changed
        .iter()
        .map(|l| json!({"cli": l.cli.as_str(), "account": l.account, "bucket": l.bucket, "window": l.window, "percent": l.percent, "resets_at": l.resets_at, "reached": l.reached}))
        .collect();
    let read = moved.as_ref().map(|(j, to)| json!({"job": j.id.as_str(), "at": to}));
    let refreshed: Vec<_> =
        limits.iter().chain(lifted.iter()).filter(|l| state.limits.get(&l.key()) != Some(l)).collect();
    if !refreshed.is_empty() || moved.is_some() {
        d.journal("limits", None, json!({"changed": what, "read": read}));
    }
    let reached: Vec<&Limit> = changed
        .iter()
        .copied()
        .filter(|l| l.reached && state.limits.get(&l.key()).is_none_or(|o| !o.reached))
        .collect();
    let mut p = Poster::for_ctx(state, ctx);
    if !reached.is_empty() {
        tell_operator(&mut p, &reached);
    }
    for l in refreshed {
        d.changes.push(Change::PutLimit(l.clone()));
    }
    p.finish(&mut d);
    if let Some((j, to)) = moved {
        let mut j = j.clone();
        j.limits_at = to;
        d.changes.push(Change::PutJob(Box::new(j)));
    }
    d
}

// An agy quota stop's row stays reached until the reset it reported: a whole read lifts it only after (fac-835).
fn stopped(l: &Limit, now: i64) -> bool {
    l.window == LIMIT_WINDOW && l.reset_ms().is_some_and(|r| r > now)
}

// Overlapping quota stops keep the latest reset an unexpired one reported: a later stop never shortens it.
fn kept_reset(state: &State, l: &Limit, now: i64) -> Limit {
    let mut l = l.clone();
    let old = state.limits.get(&l.key()).filter(|o| l.window == LIMIT_WINDOW && o.reached && !o.expired(now));
    if let Some(old) = old.filter(|o| o.reset_ms() > l.reset_ms()) {
        l.resets_at = old.resets_at;
    }
    l
}

// The operator hears of each newly reached window once, including ones reported before a turn waits.
fn tell_operator(p: &mut Poster<'_>, reached: &[&Limit]) {
    let windows: Vec<String> = reached
        .iter()
        .map(|l| {
            let reset = l.reset_ms().map_or_else(
                || "its reset unknown".to_owned(),
                |ms| {
                    let (y, mo, day, h, mi, _) = crate::state::names::civil_from_ms(ms);
                    format!("resets {y:04}-{mo:02}-{day:02} {h:02}:{mi:02} UTC")
                },
            );
            let label = match l.cli {
                Cli::Agy => l.pool_name(),
                Cli::Claude => l
                    .account
                    .as_ref()
                    .map_or_else(|| format!("{} {}", l.cli.as_str(), l.bucket), |a| p.ctx.config.pool_label(&a.id)),
                Cli::Codex => format!("{} {}", l.cli.as_str(), l.bucket),
            };
            format!("{label} {} ({reset})", l.window)
        })
        .collect();
    let text = format!(
        "A usage limit was reached: {}. The engine can choose another pool for its seats. A turn that waits can retry after reset or after the operator picks an open pool.",
        windows.join("; ")
    );
    let main = crate::messages::places::MAIN;
    let to = Some("operator");
    p.post(main, mork_types::state::Sender::Engine, to, mork_types::state::MessageKind::Engine, "", &text);
}

pub(super) fn wait(a: &mut Agent, session: &SessionSeen, until: i64, ctx: Ctx<'_>) {
    let pool = a.choice.as_ref().and_then(|c| match c.cli {
        Cli::Codex => Some(super::pools::pool(c.cli, &c.model, None)),
        Cli::Claude => session
            .rejected_pool
            .clone()
            .or_else(|| c.account.as_deref().map(|acc| super::pools::pool(c.cli, &c.model, Some(acc)))),
        Cli::Agy => None,
    });
    let pool = pool.map(|pool| mork_types::state::PoolWait { pool, since_ms: ctx.now, retry_ms: None });
    a.not_before = Some(until);
    a.status = mork_types::state::AgentStatus::Waiting { until, pool };
}

/// When a turn's reached limit resets, if it reached one (1.4.10.2). An agy rejection that gives no reset waits for its
/// model group's stored reached windows that are still ahead (fac-657, fac-661).
pub(super) fn limit_reset(state: &State, a: &Agent, session: &SessionSeen, ctx: Ctx<'_>) -> Option<i64> {
    let seat = super::models::seat(ctx.config, a);
    if session.limit_reached {
        let stored = || {
            let bucket = seat.as_ref().filter(|s| s.cli == Cli::Agy).map(|s| agy_bucket(&s.model))?;
            let reached = state.limits.values().filter(|l| l.cli == Cli::Agy && l.bucket == bucket && l.reached);
            reached.filter_map(Limit::reset_ms).filter(|r| *r > ctx.now).max()
        };
        // A reset neither gave is unknown, never 0: look again in a minute.
        let reset = session.limit_reset.map(|s| s.saturating_mul(1000)).or_else(stored).unwrap_or(ctx.now + 60_000);
        return Some(reset.max(ctx.now + 1000));
    }
    let cli = seat?.cli;
    if cli != Cli::Codex {
        return None;
    }
    let reached: Vec<&Limit> = state.limits.values().filter(|l| l.cli == Cli::Codex && l.reached).collect();
    if reached.is_empty() {
        return None;
    }
    let reset = reached.iter().filter_map(|l| l.reset_ms()).max();
    Some(reset.unwrap_or(ctx.now + 60_000).max(ctx.now))
}

//! Usage limits in the state (1.4.7.2): the latest value of each window, changed (and
//! journaled) when a read differs; fresh reads also retain when the window was last seen.

use mork_types::JobId;
use mork_types::config::{Cli, Config, agy_bucket};
use mork_types::state::Agent;
use mork_types::usage::{LIMIT_WINDOW, Limit, length_ms, short_name};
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
    let length = row.length_ms()?;
    let reported = row.reset_ms()?;
    let start = reported.checked_sub(length)?;
    let end = prediction.filter(|end| *end < reported).unwrap_or(reported);
    pace(row.percent, Some(end), Some(end.checked_sub(start)?), row.seen_ms)
}

// Two hours at normal pace seed a window's measured burn, so its first readings move its pace little.
const SEED_MS: f64 = 2.0 * 3_600_000.0;
const FIVE_HOURS_MS: f64 = 5.0 * 3_600_000.0;
const WEEK_MS: f64 = 7.0 * 86_400_000.0;

/// Use per window since the provider's start, seeded by two hours at `normal` use per window; `normal` without a
/// running provider window that holds the reading.
pub fn burn_rate(seen: i64, used: u32, reported: Option<i64>, length: i64, normal: f64) -> f64 {
    let Some(gone) = reported.map(|at| seen - (at - length)).filter(|gone| *gone >= 0) else { return normal };
    let seed = SEED_MS / length as f64;
    (f64::from(used) / 100.0 + seed * normal) / (gone as f64 / length as f64 + seed)
}

/// Normal weekly pace in a pool's five-hour window: the share of that window a week spent evenly burns in five
/// hours, by the pool's five-hour and weekly points per dollar; none for Vibe.
pub fn five_hour_normal(config: &Config, cli: Cli, bucket: &str, account: Option<&str>) -> Option<f64> {
    let five_hour = config.pool_five_hour_points_per_dollar(cli, bucket, account)?;
    let week = config.pool_points_per_dollar(cli, bucket, account)?;
    Some(five_hour / week * FIVE_HOURS_MS / WEEK_MS)
}

/// A five-hour reading's whole percentages elapsed and projected at reset: its use plus `burn_rate` at `normal` over
/// the time left, at the reading's time. None without a share, a known window, or a reading strictly inside it.
pub fn five_hour_pace(row: &Limit, normal: f64) -> Option<(u32, u64)> {
    let length = length_ms(&row.window)?;
    let reset = row.reset_ms()?;
    let (gone, _) = pace(Some(0), Some(reset), Some(length), row.seen_ms)?;
    let used = row.percent?;
    let rate = burn_rate(row.seen_ms, used, Some(reset), length, normal);
    let left = (reset - row.seen_ms) as f64 / length as f64;
    Some((gone, (f64::from(used) + 100.0 * rate * left).round() as u64))
}

/// A read of some windows: each that differs is put, with one journal line and a stream's position (1.4.7.2). A whole
/// read (Codex's) lifts a reached window it doesn't list; one newly reached is told to the operator (fac-119).
pub fn seen(state: &State, limits: &[Limit], at: Option<&(JobId, u64)>, whole: Option<Cli>, ctx: Ctx<'_>) -> Decision {
    let mut d = Decision::default();
    let limits = if of_replaced(state, at) { &[] } else { limits };
    let fresh: Vec<Limit> = limits
        .iter()
        .filter(|l| state.limits.get(&l.key()).is_none_or(|old| l.seen_ms >= old.seen_ms))
        .map(|l| kept_reset(state, l, ctx.now))
        .collect();
    let limits = fresh.as_slice();
    let listed: Vec<String> = limits.iter().map(Limit::key).collect();
    let removed =
        if whole == Some(Cli::Vibe) { super::vibe_quota::stale_identity_keys(state, limits) } else { Vec::new() };
    let newest_seen = limits.iter().map(|l| l.seen_ms).max();
    let lifted: Vec<Limit> = state
        .limits
        .values()
        .filter(|l| {
            Some(l.cli) == whole
                && l.reached
                && !listed.contains(&l.key())
                && !removed.contains(&l.key())
                && !stopped(l, ctx.now, newest_seen)
        })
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
    d.changes.extend(removed.into_iter().map(|key| Change::RemoveLimit { key }));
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

// What a turn on a replaced login reads is of the account before, not of its pool's present one.
fn of_replaced(state: &State, at: Option<&(JobId, u64)>) -> bool {
    at.and_then(|(id, _)| state.jobs.get(id)).is_some_and(|j| j.login_replaced)
}

// An agy or Vibe quota stop stays reached until its reported reset, or until a poll newer than the stop (fac-835).
fn stopped(l: &Limit, now: i64, newest_seen: Option<i64>) -> bool {
    if l.window != LIMIT_WINDOW {
        return false;
    }
    if l.reset_ms().is_some_and(|r| r > now) {
        return true;
    }
    newest_seen.is_some_and(|s| if l.cli == Cli::Vibe { s <= l.seen_ms } else { s < l.seen_ms })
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
                Cli::Agy | Cli::Vibe => l.pool_name(),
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
        Cli::Codex | Cli::Vibe => Some(super::pools::pool(c.cli, &c.model, None)),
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
    let (cli, model) = session
        .selection
        .as_ref()
        .map(|s| (s.cli, s.model.as_str()))
        .or_else(|| seat.as_ref().map(|s| (s.cli, s.model.as_str())))?;
    if cli == Cli::Vibe {
        return super::vibe_quota::reached_reset(state, ctx.now);
    }
    if cli != Cli::Codex {
        return None;
    }
    let reached: Vec<&Limit> = state.limits.values().filter(|l| codex_reached_applies(l, model, ctx.now)).collect();
    if reached.is_empty() {
        return None;
    }
    let reset = reached.iter().filter_map(|l| l.reset_ms()).max();
    Some(reset.unwrap_or(ctx.now + 60_000).max(ctx.now))
}

// Match pools::Gate::read's Codex applicability and expiry rules so fallback waits align with re-choice.
fn codex_reached_applies(l: &Limit, model: &str, now: i64) -> bool {
    l.cli == Cli::Codex
        && l.reached
        && !l.expired(now)
        && (l.bucket == model
            || l.bucket == "account" && matches!(short_name(&l.window).as_str(), LIMIT_WINDOW | "5h" | "week"))
}

//! Monthly quota gating, identity binding, and ranking conversion for the Vibe pool.

use std::collections::BTreeMap;

use mork_types::config::{Cli, Config};
use mork_types::usage::{LIMIT_WINDOW, Limit, VibeAuth, VibePoolStatus, short_name};

use super::pools::POLLED_MAX_AGE;
use super::usage::{burn_rate, pace, pace_to};
use crate::state::State;

/// Stable average weeks per month (52 / 12 = 13 / 3), applied once when ranking Vibe against weekly pools.
pub(crate) const MONTHS_TO_WEEKS: f64 = 13.0 / 3.0;

pub(super) struct VibeGate {
    pub(super) spare: u32,
    pub(super) shut: bool,
    pub(super) gap: bool,
    pub(super) reached: bool,
    pub(super) auth_blocked: bool,
    pub(super) burn: Option<(f64, f64, u32)>,
}

/// Whether Vibe's sign-in and Pro/PAYG eligibility state permits launch with a valid identity.
pub(crate) fn auth_ok(status: &VibePoolStatus) -> bool {
    status.auth == VibeAuth::Ready && status.identity.as_ref().is_some_and(mork_types::usage::VibeIdentity::is_valid)
}

/// Whether `cli` is Vibe without a configured `[pools.vibe].points_per_dollar` calibration rate.
pub(crate) fn uncalibrated(config: &Config, cli: Cli, account: Option<&str>) -> bool {
    cli == Cli::Vibe && config.pool_points_per_dollar(cli, "account", account).is_none()
}

/// Converts a task's raw USD estimate into ranking points, scaling Vibe's monthly rate once by `13/3`.
pub(crate) fn ranking_price(cli: Cli, raw_price: f64, pts_per_usd: f64) -> f64 {
    let scale = if cli == Cli::Vibe { MONTHS_TO_WEEKS } else { 1.0 };
    raw_price * pts_per_usd * scale
}

// Unattributed Vibe quota stops still close the pool; identity-bound stops apply only to the current identity.
fn limit_stopped(limits: &BTreeMap<String, Limit>, now: i64, current_id: Option<&str>, retry: Option<i64>) -> bool {
    limits.values().any(|l| {
        let old = retry.is_some_and(|at| l.seen_ms < at);
        let applies = l.account.as_ref().is_none_or(|a| current_id == Some(a.id.as_str()));
        l.cli == Cli::Vibe
            && l.bucket == "account"
            && short_name(&l.window) == LIMIT_WINDOW
            && l.reached
            && !l.expired(now)
            && !old
            && applies
    })
}

/// Evaluates Vibe's monthly allowance fail-closed so `Burn` cannot waive missing, stale, non-Pro,
/// PAYG-blocked, or identity-mismatched eligibility.
pub(super) fn gate(
    limits: &BTreeMap<String, Limit>,
    now: i64,
    status: &VibePoolStatus,
    retry: Option<i64>,
) -> VibeGate {
    let mut out = VibeGate { spare: 0, shut: true, gap: true, reached: false, auth_blocked: true, burn: None };
    let current_id = status.identity.as_ref().filter(|_| auth_ok(status)).map(mork_types::usage::VibeIdentity::key);
    let stopped = limit_stopped(limits, now, current_id.as_deref(), retry);
    out.reached = stopped;
    let Some(id_key) = current_id else { return out };
    let Some(row) = limits.values().find(|l| {
        l.cli == Cli::Vibe
            && l.bucket == "account"
            && short_name(&l.window) == "month"
            && l.account.as_ref().is_some_and(|a| a.id == id_key)
    }) else {
        return out;
    };
    if row.expired(now) || now.saturating_sub(row.seen_ms) > POLLED_MAX_AGE {
        return out;
    }
    let (Some(used), Some(reset), Some(length)) = (row.percent, row.reset_ms(), row.length_ms()) else {
        return out;
    };
    let old = retry.is_some_and(|at| row.seen_ms < at);
    if used >= 100 || (row.reached && !old) {
        return VibeGate { spare: 0, shut: true, gap: false, reached: true, auth_blocked: false, burn: None };
    }
    let (spare, time, rate) = month_pace(row, now, used, reset, length);
    VibeGate {
        spare: if stopped { 0 } else { spare },
        shut: stopped,
        gap: false,
        reached: stopped,
        auth_blocked: false,
        burn: Some((time, rate, used)),
    }
}

fn month_pace(row: &Limit, now: i64, used: u32, reset: i64, length: i64) -> (u32, f64, f64) {
    let time = (reset - now) as f64 / length as f64;
    let rate = burn_rate(row.seen_ms, used, Some(reset), length, 1.0);
    let projection = pace_to(row, None);
    let elapsed = pace(Some(0), Some(reset), Some(length), now);
    let spare = match (projection, elapsed) {
        (Some((_, end)), Some((gone, _))) => {
            u32::try_from((100_u64.saturating_sub(end) * u64::from(gone) + 50) / 100).unwrap_or(0)
        }
        _ => 0,
    };
    (spare, time, rate)
}

/// Keys of stored Vibe rows bound to a prior identity when a whole Vibe read carries a new account.
pub(crate) fn stale_identity_keys(state: &State, limits: &[Limit]) -> Vec<String> {
    let Some(new_id) =
        limits.iter().find_map(|l| (l.cli == Cli::Vibe).then(|| l.account.as_ref().map(|a| a.id.as_str())).flatten())
    else {
        return Vec::new();
    };
    state
        .limits
        .values()
        .filter(|l| l.cli == Cli::Vibe && l.account.as_ref().is_some_and(|a| a.id != new_id))
        .map(Limit::key)
        .collect()
}

/// Formats `none_open` suffixes for pools missing a monthly price or Vibe calibration rate.
pub(super) fn missing_pool_notes(
    unpriced: &std::collections::BTreeSet<String>,
    uncalibrated: &std::collections::BTreeSet<String>,
) -> String {
    let mut out = String::new();
    if !unpriced.is_empty() {
        let names: Vec<&str> = unpriced.iter().map(String::as_str).collect();
        out.push_str(&format!("; [pools] has no monthly price for {}", names.join(", ")));
    }
    if !uncalibrated.is_empty() {
        out.push_str("; [pools.vibe] has no points_per_dollar calibration");
    }
    out
}

/// Latest unexpired reset across reached or exhausted Vibe rows (`month` or `limit`).
pub(crate) fn reached_reset(state: &State, now: i64) -> Option<i64> {
    let reached: Vec<&Limit> = state
        .limits
        .values()
        .filter(|l| l.cli == Cli::Vibe && l.bucket == "account" && (l.reached || l.percent.is_some_and(|p| p >= 100)))
        .collect();
    if reached.is_empty() {
        return None;
    }
    let reset = reached.iter().filter_map(|l| l.reset_ms()).filter(|r| *r > now).max();
    Some(reset.unwrap_or(now + 60_000).max(now))
}

/// Moves a seat off Vibe on mid-turn OIDC auth expiry, or parks it waiting on `mork login vibe`.
pub(crate) fn wait_for_auth(
    p: &mut crate::post::Poster<'_>,
    a: &mut mork_types::state::Agent,
    ctx: crate::decide::Ctx<'_>,
) {
    let moved = super::models::turn_elsewhere(p.state, a, ctx, "vibe") || super::choice::after_limit(p, a, ctx, true);
    if a.retiring.is_some() || !moved {
        super::pools::wait_for_sign_in(a, "vibe".into(), ctx.now);
    } else {
        a.status = mork_types::state::AgentStatus::Idle;
        a.not_before = None;
    }
}

/// Wakes seats parked on Vibe sign-in once Vibe returns to `VibeAuth::Ready` with a valid identity.
pub(crate) fn wake_auth_waiters(p: &mut crate::post::Poster<'_>, ctx: crate::decide::Ctx<'_>) {
    if !auth_ok(ctx.vibe_status) {
        return;
    }
    let waiting = p.agents_where(|a| {
        a.not_before == Some(super::pools::AUTH_WAIT)
            && matches!(&a.status, mork_types::state::AgentStatus::Waiting { pool: Some(w), .. } if w.pool == "vibe")
    });
    for mut a in waiting {
        a.status = mork_types::state::AgentStatus::Idle;
        a.not_before = None;
        p.put_agent(a);
    }
}

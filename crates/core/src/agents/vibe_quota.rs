//! Monthly quota gating, identity binding, and ranking conversion for the Vibe pool.

use std::collections::BTreeMap;

use mork_types::config::{Cli, vibe_units_per_usd};
use mork_types::usage::{LIMIT_WINDOW, Limit, VibeAuth, VibeBudgetView, VibePoolStatus, short_name};

use super::pools::{Burn, POLLED_MAX_AGE, period_pace};
use crate::decide::Ctx;
use crate::state::State;

/// Stable average weeks per month (52 / 12 = 13 / 3), applied once when ranking Vibe against weekly pools.
pub(crate) const MONTHS_TO_WEEKS: f64 = 13.0 / 3.0;

pub(super) struct VibeGate {
    pub(super) spare: u32,
    pub(super) shut: bool,
    pub(super) gap: bool,
    pub(super) reached: bool,
    pub(super) auth_blocked: bool,
    pub(super) burn: Option<Burn>,
}

/// Whether Vibe's sign-in and Pro/PAYG eligibility state permits launch with a valid identity.
pub(crate) fn auth_ok(status: &VibePoolStatus) -> bool {
    status.auth == VibeAuth::Ready && status.identity.as_ref().is_some_and(mork_types::usage::VibeIdentity::is_valid)
}

/// Trims `raw` and returns an uppercased three-letter ASCII currency code, dropping malformed text.
pub fn currency_code(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    (trimmed.len() == 3 && trimmed.bytes().all(|b| b.is_ascii_alphabetic())).then(|| trimmed.to_ascii_uppercase())
}

/// Computes `100 * units_per_usd / amount`, accepting only finite positive non-subnormal inputs and output.
pub fn usable_rate(amount: f64, units_per_usd: f64) -> Option<f64> {
    if !amount.is_finite() || amount <= 0.0 || amount.is_subnormal() {
        return None;
    }
    if !units_per_usd.is_finite() || units_per_usd <= 0.0 || units_per_usd.is_subnormal() {
        return None;
    }
    let rate = 100.0 * units_per_usd / amount;
    (rate.is_finite() && rate > 0.0 && !rate.is_subnormal()).then_some(rate)
}

/// Derives Vibe's monthly percentage points per estimated USD from verified billing, or explains why none is usable.
pub fn rate(status: &VibePoolStatus, now: i64) -> Result<f64, String> {
    if !auth_ok(status) {
        return Err(status
            .detail
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| "Vibe billing is not verified".into()));
    }
    let Some(budget) = &status.budget else {
        return Err("Vibe budget allowance is missing; awaiting billing check".into());
    };
    if budget.reset_ms <= now {
        return Err("Vibe budget reset_at has passed; awaiting billing check".into());
    }
    if now.saturating_sub(budget.seen_ms) > POLLED_MAX_AGE {
        return Err("Vibe billing reading is stale; awaiting billing check".into());
    }
    let Some(currency) = budget.currency.as_deref().and_then(currency_code) else {
        return Err("Vibe billing currency is missing".into());
    };
    let Some(units) = vibe_units_per_usd(&currency) else {
        return Err(format!("Vibe billing currency {currency} is unsupported"));
    };
    usable_rate(budget.amount, units).ok_or_else(|| "Vibe initial_budget yields an unusable rate".into())
}

/// Monthly Vibe rate from verified billing when `cli == Cli::Vibe`, otherwise `Config::pool_points_per_dollar`.
pub(crate) fn period_rate(ctx: Ctx<'_>, cli: Cli, bucket: &str, account: Option<&str>) -> Option<f64> {
    if cli == Cli::Vibe {
        rate(ctx.vibe_status, ctx.now).ok()
    } else {
        ctx.config.pool_points_per_dollar(cli, bucket, account)
    }
}

pub(crate) fn check_cli(ctx: Ctx<'_>, cli: Cli) -> Result<(), String> {
    if cli == Cli::Vibe { rate(ctx.vibe_status, ctx.now).map(drop) } else { Ok(()) }
}

pub(crate) fn auto_blocked(ctx: Ctx<'_>, cli: Cli) -> bool {
    cli == Cli::Vibe && (ctx.config.pool_monthly("vibe").is_none() || rate(ctx.vibe_status, ctx.now).is_err())
}

/// Builds the `usage` view's Vibe allowance snapshot (while Ready, fresh, and unexpired) and any unusable-rate reason.
pub fn usage_view(status: &VibePoolStatus, now: i64) -> (Option<VibeBudgetView>, Option<String>) {
    let derived = rate(status, now);
    let budget = status
        .budget
        .as_ref()
        .filter(|b| auth_ok(status) && b.reset_ms > now && now.saturating_sub(b.seen_ms) <= POLLED_MAX_AGE)
        .map(|b| VibeBudgetView {
            amount: b.amount,
            currency: b.currency.as_deref().and_then(currency_code),
            points_per_dollar: derived.as_ref().ok().copied(),
        });
    (budget, derived.err())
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
    let (spare, burn) = period_pace(row, now, used, reset, Some(reset), length, None);
    VibeGate {
        spare: if stopped { 0 } else { spare.unwrap_or(0) },
        shut: stopped,
        gap: false,
        reached: stopped,
        auth_blocked: false,
        burn: Some(burn),
    }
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

/// Formats `none_open` suffixes for pools missing a monthly price or a usable Vibe rate.
pub(super) fn missing_pool_notes(unpriced: &std::collections::BTreeSet<String>, vibe_issue: Option<&str>) -> String {
    let mut out = String::new();
    if !unpriced.is_empty() {
        let names: Vec<&str> = unpriced.iter().map(String::as_str).collect();
        out.push_str(&format!("; [pools] has no monthly price for {}", names.join(", ")));
    }
    if let Some(issue) = vibe_issue {
        out.push_str(&format!("; {issue}"));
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

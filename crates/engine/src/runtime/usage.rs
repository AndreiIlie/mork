use mork_core::agents::pools::claude_auth;
use mork_core::agents::resets;
use mork_core::agents::usage::{five_hour_normal, five_hour_pace, pace_to};
use mork_core::state::State;
use mork_types::config::{Cli, Config, MODEL_CATALOG, agy_bucket};
use mork_types::usage::{ClaudeAuth, Limit, LimitView, VibeAuth, pool_name};
use mork_types::view::{PoolView, Share};

use crate::claude_accounts::Accounts;
use crate::cli::limits::ACCOUNT;
use mork_types::usage::short_name;

/// The configured Claude pools Usage lists and the logins that gate them, plus live Vibe eligibility.
#[derive(Clone, Copy)]
pub(super) struct Claude<'a> {
    pub config: &'a Config,
    pub accounts: &'a Accounts,
    pub vibe: &'a mork_types::usage::VibePoolStatus,
}

impl super::Engine {
    pub(super) fn claude_pools(&self) -> Claude<'_> {
        Claude {
            config: &self.ctx.config,
            accounts: &self.views_cache.claude_accounts,
            vibe: &self.views_cache.vibe_status,
        }
    }
}

impl Claude<'_> {
    // A configured pool's place in the configuration's order.
    fn order(&self, name: &str) -> Option<usize> {
        self.config.claude_pools().position(|(pool, _)| pool == name)
    }

    fn auth(&self, state: &State, name: &str) -> ClaudeAuth {
        claude_auth(state, self.config, &self.accounts.statuses, name)
    }
}

struct Reading<'a> {
    limit: &'a Limit,
    name: String,
    order: usize,
    window: String,
    reset_ms: Option<i64>,
    prediction: Option<i64>,
    stale: bool,
    signed_out: bool,
    pace: Option<(u32, u64)>,
}

// Claude readings are listed only for a configured pool, signed out while its login can't run.
fn readings<'a>(state: &'a State, now: i64, claude: Claude<'_>) -> Vec<Reading<'a>> {
    let mut out: Vec<_> = state
        .limits
        .values()
        .filter_map(|l| {
            let Some(account) = l.account.as_ref().filter(|_| l.cli == Cli::Claude) else {
                if l.cli == Cli::Claude {
                    return None;
                }
                let signed_out = l.cli == Cli::Vibe && claude.vibe.auth != VibeAuth::Ready;
                return Some(reading(state, now, l, claude.config, (l.pool_name(), 0), signed_out));
            };
            let order = claude.order(&account.id)?;
            let signed_out = claude.auth(state, &account.id) != ClaudeAuth::Ready;
            let name = (claude.config.pool_label(&account.id), order);
            Some(reading(state, now, l, claude.config, name, signed_out))
        })
        .collect();
    out.sort_by_key(|r| {
        let window = match r.window.as_str() {
            "5h" => 0,
            "week" => 1,
            "fable" => 2,
            _ => 3,
        };
        let agy_3p = r.limit.cli == Cli::Agy && r.limit.bucket != ACCOUNT;
        (
            r.limit.cli != Cli::Claude,
            r.limit.cli.as_str(),
            agy_3p,
            r.order,
            r.name.clone(),
            r.limit.bucket != ACCOUNT,
            window,
        )
    });
    out
}

// A five-hour window projects at its seeded burn rate, as routing paces it; any other at its rate since its start.
fn reading<'a>(
    state: &State,
    now: i64,
    l: &'a Limit,
    config: &Config,
    (name, order): (String, usize),
    signed_out: bool,
) -> Reading<'a> {
    let reset_ms = l.reset_ms();
    let stale = l.expired(now);
    let window = short_name(&l.window);
    let weekly = window == "fable" || window.starts_with("week");
    let prediction = weekly.then(|| resets::predicted(state, &l.pool_key(), now)).flatten();
    let account = l.account.as_ref().map(|a| a.id.as_str());
    let pace = match window.as_str() {
        _ if stale => None,
        "5h" => five_hour_normal(config, l.cli, &l.bucket, account).and_then(|n| five_hour_pace(l, n)),
        _ => pace_to(l, prediction),
    };
    Reading { limit: l, name, order, window, reset_ms, prediction, stale, signed_out, pace }
}

fn pool(r: &Reading<'_>) -> bool {
    match r.limit.cli {
        Cli::Claude => r.limit.bucket == ACCOUNT && ["5h", "week", "fable"].contains(&r.window.as_str()),
        Cli::Codex => r.limit.bucket == ACCOUNT && r.window == "week",
        Cli::Agy => {
            [ACCOUNT, mork_types::config::AGY_3P_BUCKET].contains(&r.limit.bucket.as_str())
                && ["5h", "week"].contains(&r.window.as_str())
        }
        Cli::Vibe => r.limit.bucket == ACCOUNT && r.window == "month",
    }
}

fn age(ms: i64) -> String {
    let minutes = ms.max(0) / 60_000;
    match minutes {
        n if n >= 1440 => format!("{}d", n / 1440),
        n if n >= 60 => format!("{}h", n / 60),
        n => format!("{n}m"),
    }
}

pub(super) fn shares(state: &State, now: i64, claude: Claude<'_>) -> Vec<Share> {
    readings(state, now, claude)
        .into_iter()
        .filter(|r| pool(r) && (r.limit.percent.is_some() || r.limit.reached))
        .map(|r| {
            let seen = state.limits.values().filter(|l| l.account == r.limit.account).map(|l| l.seen_ms).max();
            Share {
                pool_id: r.limit.pool_key(),
                cli: r.name,
                window: r.window,
                percent: r.limit.percent,
                reached: r.limit.reached,
                stale: r.stale,
                reset_ms: r.reset_ms,
                length_ms: r.limit.length_ms(),
                early_reset_ms: r.prediction,
                ends_percent: r.pace.map(|(_, end)| end),
                signed_out: r.signed_out,
                read_ago: r.signed_out.then(|| age(now.saturating_sub(seen.unwrap_or(r.limit.seen_ms)))),
            }
        })
        .collect()
}

// A pool Usage lists: its name, the key its stance is held under, its Claude pool, and whether no window of it has a
// reading.
struct PoolRef {
    name: String,
    key: String,
    claude: Option<String>,
    unread: bool,
}

// Pools with a reading in Usage's order, then those that gave none: the configured Claude pools in their order, and
// the catalog's other pools.
fn pool_refs(state: &State, now: i64, claude: Claude<'_>) -> Vec<PoolRef> {
    let mut out: Vec<PoolRef> = Vec::new();
    let read = readings(state, now, claude);
    let shown = read.iter().filter(|r| pool(r) && (r.limit.percent.is_some() || r.limit.reached)).map(|r| {
        let account = r.limit.account.as_ref().filter(|_| r.limit.cli == Cli::Claude).map(|a| a.id.clone());
        (r.name.clone(), r.limit.pool_key(), account, false)
    });
    let pools = claude.config.claude_pools().map(|(name, _)| {
        let key = mork_types::usage::pool_key(Cli::Claude, ACCOUNT, Some(name));
        (claude.config.pool_label(name), key, Some(name.to_owned()), true)
    });
    let others = MODEL_CATALOG.iter().filter(|(cli, _, _)| *cli != Cli::Claude).map(|&(cli, model, _)| {
        let name = pool_name(cli, agy_bucket(model));
        (name.clone(), name, None, true)
    });
    for (name, key, claude, unread) in shown.chain(pools).chain(others) {
        if !out.iter().any(|p| p.key == key) {
            out.push(PoolRef { name, key, claude, unread });
        }
    }
    out
}

/// Every pool with the stance in force on it, for the screen and the `usage` answer.
pub(super) fn pools(state: &State, now: i64, claude: Claude<'_>) -> Vec<PoolView> {
    let held = |key: &str| state.stances.get(key).filter(|h| h.in_force(now));
    pool_refs(state, now, claude)
        .into_iter()
        .map(|p| {
            let held = held(&p.key);
            let reset_ms = mork_core::agents::stance::weekly_reset(state, &p.key, now);
            let (vibe_budget, vibe_issue) = if p.key == "vibe" {
                mork_core::agents::vibe_quota::usage_view(claude.vibe, now)
            } else {
                (None, None)
            };
            PoolView {
                early_reset_ms: resets::manual(state, &p.key, now),
                feed_reset: resets::feed(state, &p.key, now).cloned(),
                can_reset: resets::supported(&p.key),
                auth: p.claude.map(|name| claude.auth(state, &name)),
                vibe_auth: (p.key == "vibe").then_some(claude.vibe.auth),
                vibe_budget,
                vibe_issue,
                id: p.key,
                name: p.name,
                stance: held.map(|h| h.stance),
                until_ms: held.and_then(|h| h.until_ms),
                reset_ms,
                unread: p.unread,
            }
        })
        .collect()
}

/// Resolves a `stance` selector against the pools Usage lists, with an exact pool ID taking precedence.
pub(super) fn pool_key(state: &State, now: i64, claude: Claude<'_>, selector: &str) -> Result<String, String> {
    let all = pool_refs(state, now, claude);
    if let Some(pool) = all.iter().find(|p| p.key == selector) {
        return Ok(pool.key.clone());
    }
    let mut named = all.iter().filter(|p| p.name == selector);
    match (named.next(), named.next()) {
        (Some(p), None) => Ok(p.key.clone()),
        (Some(_), Some(_)) => Err(format!("more than one pool shows as `{selector}`")),
        (None, _) => {
            let names: Vec<&str> = all.iter().map(|p| p.name.as_str()).collect();
            Err(format!("no pool named `{selector}`; Usage shows: {}", names.join(", ")))
        }
    }
}

// Weeks before five-hour windows, so a week wins Cards Left's ties.
pub(super) fn quota_pools(state: &State, now: i64, claude: Claude<'_>) -> Vec<mork_core::views::burn::QuotaPool> {
    let mut read: Vec<_> = readings(state, now, claude).into_iter().filter(|r| pool(r)).collect();
    read.retain(|r| matches!(r.window.as_str(), "week" | "month" | "5h"));
    read.sort_by_key(|r| r.window == "5h");
    read.into_iter()
        .map(|r| mork_core::views::burn::QuotaPool {
            id: r.limit.pool_key(),
            name: r.name,
            window: r.window,
            cli: r.limit.cli,
            bucket: r.limit.bucket.clone(),
            percent: r.limit.percent,
            reached: r.limit.reached,
            stale: r.stale,
            signed_out: r.signed_out,
            reset_ms: r.reset_ms,
            length_ms: r.limit.length_ms(),
        })
        .collect()
}

pub(super) fn answer(state: &State, now: i64, claude: Claude<'_>, pools: &[PoolView]) -> (Vec<String>, Vec<LimitView>) {
    let readings = readings(state, now, claude);
    let mut lines: Vec<_> = readings.iter().filter(|r| pool(r)).map(|r| line(r, now)).collect();
    for p in pools {
        let Some(reset) = p.reset_ms else { continue };
        if let Some(manual) = p.early_reset_ms {
            lines.push(format!(
                "{}: early reset in {}, next weekly reset in {}",
                p.name,
                age(manual - now),
                age(reset - now)
            ));
        }
        if let Some(feed) = &p.feed_reset {
            let note = feed.note.as_ref().map_or_else(String::new, |n| format!(" — {n}"));
            let (at, next) = (age(feed.at_ms - now), age(reset - now));
            lines.push(format!("{}: announced reset in {at}, next weekly reset in {next}{note}", p.name));
        }
    }
    let limits = readings
        .iter()
        .map(|r| {
            let l = r.limit;
            let source = match l.cli {
                Cli::Claude => "claude's stream (rate_limit_event)",
                Cli::Codex => "codex's limits read (app-server)",
                Cli::Agy => "agy's limits read (agy usage --json)",
                Cli::Vibe => "vibe's billing read (vibe-app-server + Mistral billing API)",
            };
            LimitView {
                cli: l.cli,
                account: l.account.clone(),
                bucket: l.bucket.clone(),
                window: r.window.clone(),
                name: l.window.clone(),
                percent: l.percent,
                resets_at: l.resets_at,
                reached: l.reached,
                seen_ms: l.seen_ms,
                length_ms: l.length_ms(),
                source: source.to_owned(),
                age_ms: now.saturating_sub(l.seen_ms),
                unknown: l.percent.is_none().then(|| "the CLI gave no share for this window".to_owned()),
            }
        })
        .collect();
    (lines, limits)
}

fn line(r: &Reading<'_>, now: i64) -> String {
    let used =
        if r.stale { "stale".into() } else { r.limit.percent.map_or_else(|| "?".into(), |p| format!("{p}% used")) };
    let mut out = format!("{} {}: {used}", r.name, r.window);
    if let Some((gone, end)) = r.pace {
        let period = match r.window.as_str() {
            "5h" => "window",
            "month" => "month",
            _ => "week",
        };
        out.push_str(&format!(", {gone}% of the {period} gone: ends near {end}%"));
    }
    if let Some(prediction) = r.prediction {
        let reset = resets::effective(r.reset_ms, Some(prediction), now).unwrap_or(prediction);
        out.push_str(&format!(", resets in {}", age(reset - now)));
    }
    if r.signed_out {
        out.push_str(&format!(" (read {} ago)", age(now.saturating_sub(r.limit.seen_ms))));
    }
    out
}

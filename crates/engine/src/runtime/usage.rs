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

#[cfg(test)]
mod tests {
    use super::*;

    const MISSING_VIBE: mork_types::usage::VibePoolStatus = mork_types::usage::VibePoolStatus {
        auth: VibeAuth::Missing,
        identity: None,
        stamp: None,
        detail: None,
        budget: None,
    };

    fn config(pools: &str) -> Config {
        crate::config::parse(&format!("[mork]\n[git]\nauthor='Example'\n{pools}")).unwrap()
    }

    fn key(state: &State, claude: Claude<'_>, name: &str) -> Result<String, String> {
        pool_key(state, 1, claude, name)
    }

    #[test]
    fn usage_identifies_manual_and_provider_dates_and_an_unread_prediction() {
        use mork_types::usage::{ResetEntry, ResetSource::Feed, ResetSource::Manual};
        let mut state = State::default();
        let (config, accounts) = (config(""), Accounts::default());
        let accounts = Claude { config: &config, accounts: &accounts, vibe: &MISSING_VIBE };
        let now = 1_800_000_000_000;
        let first = now + 3_600_000;
        let later = first + 86_400_000;
        state.pool_resets.insert(("codex".into(), Manual), ResetEntry { at_ms: later, note: None, url: None });
        let (lines, _) = answer(&state, now, accounts, &pools(&state, now, accounts));
        assert!(lines.iter().any(|l| l == "codex: early reset in 1d, next weekly reset in 1d"));
        let week = Limit {
            cli: Cli::Codex,
            account: None,
            bucket: ACCOUNT.into(),
            window: "week".into(),
            seen_ms: now,
            percent: Some(19),
            resets_at: Some(first),
            reached: false,
        };
        state.limits.insert(week.key(), week);
        let (lines, raw) = answer(&state, now, accounts, &pools(&state, now, accounts));
        assert!(lines.iter().any(|l| l == "codex: early reset in 1d, next weekly reset in 1h"));
        assert_eq!(raw[0].resets_at, Some(first));
        let shares = shares(&state, now, accounts);
        assert_eq!((shares[0].early_reset_ms, shares[0].reset_ms), (Some(later), Some(first)));
        assert!(lines.iter().all(|l| !l.contains("announced")));
        let between = first + 3_600_000;
        let entry = ResetEntry { at_ms: between, note: Some("banked: x".into()), url: None };
        state.pool_resets.insert(("codex".into(), Feed), entry.clone());
        let views = pools(&state, now, accounts);
        let codex = views.iter().find(|p| p.id == "codex").unwrap();
        assert_eq!((codex.early_reset_ms, codex.feed_reset.as_ref()), (Some(later), Some(&entry)));
        let (lines, _) = answer(&state, now, accounts, &views);
        assert!(lines.iter().any(|l| l == "codex: announced reset in 2h, next weekly reset in 1h — banked: x"));
        assert_eq!(super::shares(&state, now, accounts)[0].early_reset_ms, Some(between));
        let gone = pools(&state, between, accounts);
        assert!(gone.iter().all(|p| p.feed_reset.is_none()));
        assert!(answer(&state, between, accounts, &gone).0.iter().all(|l| !l.contains("announced")));
        assert!(
            answer(&state, later, accounts, &pools(&state, later, accounts))
                .0
                .iter()
                .all(|l| !l.contains("early reset"))
        );
    }

    #[test]
    fn elapsed_share_and_projection_run_from_the_provider_start_to_an_early_reset() {
        let mut state = State::default();
        let (now, hour) = (1_800_000_000_000, 3_600_000);
        let week = Limit {
            cli: Cli::Codex,
            account: None,
            bucket: ACCOUNT.into(),
            window: "week".into(),
            seen_ms: now,
            percent: Some(20),
            resets_at: Some(now - 6 * hour + 7 * 24 * hour),
            reached: false,
        };
        state.limits.insert(week.key(), week);
        let early = mork_types::usage::ResetEntry { at_ms: now + 18 * hour, note: None, url: None };
        state.pool_resets.insert(("codex".into(), mork_types::usage::ResetSource::Manual), early);
        let (config, accounts) = (config(""), Accounts::default());
        let accounts = Claude { config: &config, accounts: &accounts, vibe: &MISSING_VIBE };
        let (lines, _) = answer(&state, now, accounts, &pools(&state, now, accounts));
        let line = "codex week: 20% used, 25% of the week gone: ends near 80%, resets in 18h";
        assert!(lines.iter().any(|l| l == line), "{lines:?}");
        assert_eq!(shares(&state, now, accounts)[0].ends_percent, Some(80));

        // fac-899: 10% ten minutes into a five-hour window projects 41% at its seeded rate, not 300%.
        let minute = 60_000;
        let short = Limit {
            cli: Cli::Agy,
            account: None,
            bucket: ACCOUNT.into(),
            window: "5h".into(),
            seen_ms: now,
            percent: Some(10),
            resets_at: Some(now + 290 * minute),
            reached: false,
        };
        state.limits.insert(short.key(), short);
        let (lines, _) = answer(&state, now, accounts, &pools(&state, now, accounts));
        let line = "agy gemini 5h: 10% used, 3% of the window gone: ends near 41%";
        assert!(lines.iter().any(|l| l.starts_with(line)), "{lines:?}");
    }

    #[test]
    fn a_pool_name_resolves_to_its_key_or_lists_what_usage_shows() {
        let mut state = State::default();
        let week = Limit {
            cli: Cli::Codex,
            account: None,
            bucket: ACCOUNT.into(),
            window: "week".into(),
            percent: Some(5),
            resets_at: Some(2_000_000_000),
            reached: false,
            seen_ms: 1,
        };
        state.limits.insert(week.key(), week);
        let accounts = Accounts::default();
        let mut config = config("[pools.max]\ncli='claude'\n[pools.work]\ncli='claude'\nlabel='claude team'\n");
        let claude = Claude { config: &config, accounts: &accounts, vibe: &MISSING_VIBE };
        assert_eq!(key(&state, claude, "codex").unwrap(), "codex");
        assert_eq!(key(&state, claude, "claude max").unwrap(), "claude max");
        assert_eq!(key(&state, claude, "claude team").unwrap(), "claude work");
        assert_eq!(key(&state, claude, "agy 3p").unwrap(), "agy 3p");
        assert!(pools(&state, 1, claude).iter().any(|p| p.id == "agy 3p" && p.unread));
        let unknown = key(&state, claude, "other").unwrap_err();
        assert_eq!(
            unknown,
            "no pool named `other`; Usage shows: codex, claude max, claude team, agy gemini, agy 3p, vibe"
        );
        let same = mork_types::config::PoolConfig::claude(Some("claude team".into()), None);
        config.pools.insert("old".into(), same);
        let claude = Claude { config: &config, accounts: &accounts, vibe: &MISSING_VIBE };
        assert!(key(&state, claude, "claude team").unwrap_err().contains("more than one pool"));
    }

    #[test]
    fn only_claude_and_codex_pools_offer_an_early_reset() {
        let (config, accounts) = (config("[pools.a1]\ncli='claude'\n"), Accounts::default());
        let claude = Claude { config: &config, accounts: &accounts, vibe: &MISSING_VIBE };
        let offered: std::collections::BTreeMap<String, bool> =
            pools(&State::default(), 1, claude).into_iter().map(|p| (p.id, p.can_reset)).collect();
        let expected =
            [("claude a1", true), ("codex", true), ("agy gemini", false), ("agy 3p", false), ("vibe", false)];
        assert_eq!(offered, expected.map(|(id, can)| (id.to_owned(), can)).into());
    }

    fn claude_week(account: &str, percent: u32) -> Limit {
        Limit {
            cli: Cli::Claude,
            account: Some(mork_types::usage::Account { id: account.into(), plan: String::new() }),
            bucket: ACCOUNT.into(),
            window: "week".into(),
            percent: Some(percent),
            resets_at: Some(2_000_000_000),
            reached: false,
            seen_ms: 1,
        }
    }

    #[test]
    fn claude_pools_list_in_config_order_by_label_signed_out_unless_their_login_runs() {
        use mork_types::usage::ClaudeAccountStatus;
        let config = config("[pools.team]\ncli='claude'\nlabel='claude team'\n[pools.max]\ncli='claude'\n");
        let mut accounts = Accounts::default();
        accounts.statuses.insert("team".into(), ClaudeAccountStatus::ready_with("s1"));
        accounts.statuses.insert("max".into(), ClaudeAccountStatus::ready_with("s2"));
        let mut state = State::default();
        for week in [claude_week("max", 10), claude_week("team", 20), claude_week("removed", 30)] {
            state.limits.insert(week.key(), week);
        }
        let claude = Claude { config: &config, accounts: &accounts, vibe: &MISSING_VIBE };
        let names =
            |state: &State| shares(state, 1, claude).into_iter().map(|s| (s.cli, s.signed_out)).collect::<Vec<_>>();
        assert_eq!(names(&state), [("claude team".to_owned(), false), ("claude max".to_owned(), false)]);
        let auth = |state: &State| pools(state, 1, claude).into_iter().map(|p| (p.id, p.auth)).collect::<Vec<_>>();
        let ready = Some(ClaudeAuth::Ready);
        let codex = ("codex".to_owned(), None);
        assert_eq!(auth(&state)[..3], [("claude team".to_owned(), ready), ("claude max".to_owned(), ready), codex]);
        // The stamp its turn failed on expires the pool until its login changes.
        state.auth_expired.insert("team".into(), "s1".into());
        assert_eq!(names(&state), [("claude team".to_owned(), true), ("claude max".to_owned(), false)]);
        assert_eq!(auth(&state)[0], ("claude team".to_owned(), Some(ClaudeAuth::Expired)));
    }

    #[test]
    fn vibe_pool_view_surfaces_auth_budget_issue_and_month_window() {
        let now = 1_800_000_000_000_i64;
        let reset = now + 15 * 86_400_000;
        let cfg = config("[pools.vibe]\nmonthly = 15\n");
        let accounts = Accounts::default();
        let id = mork_types::usage::VibeIdentity {
            account_id: "a1".into(),
            organization_id: "o1".into(),
            workspace_id: "w1".into(),
        };
        let mut state = State::default();
        let month = Limit {
            cli: Cli::Vibe,
            account: Some(mork_types::usage::Account { id: id.key(), plan: "pro".into() }),
            bucket: ACCOUNT.into(),
            window: "month".into(),
            percent: Some(25),
            resets_at: Some(reset / 1000),
            reached: false,
            seen_ms: now,
        };
        state.limits.insert(month.key(), month);
        let unready = Claude { config: &cfg, accounts: &accounts, vibe: &MISSING_VIBE };
        let pv = pools(&state, now, unready).into_iter().find(|p| p.id == "vibe").unwrap();
        assert_eq!((pv.vibe_auth, pv.vibe_budget, pv.can_reset), (Some(VibeAuth::Missing), None, false));
        assert!(pv.vibe_issue.is_some());
        assert!(shares(&state, now, unready).iter().find(|s| s.pool_id == "vibe").unwrap().signed_out);

        let budget = |amount, currency: Option<&str>, reset_ms, seen_ms| mork_types::usage::VibeBudget {
            amount,
            currency: currency.map(str::to_owned),
            reset_ms,
            seen_ms,
        };
        let ready_usd =
            mork_types::usage::VibePoolStatus::ready_with(id.clone(), "stamp", budget(300.0, Some("USD"), reset, now));
        let pv_usd = pools(&state, now, Claude { config: &cfg, accounts: &accounts, vibe: &ready_usd })
            .into_iter()
            .find(|p| p.id == "vibe")
            .unwrap();
        assert_eq!(pv_usd.vibe_auth, Some(VibeAuth::Ready));
        assert_eq!(pv_usd.vibe_issue, None);
        let vb = pv_usd.vibe_budget.as_ref().unwrap();
        assert_eq!((vb.amount, vb.currency.as_deref()), (300.0, Some("USD")));
        assert!((vb.points_per_dollar.unwrap() - 1.0 / 3.0).abs() < 1e-12);
        assert!(
            !shares(&state, now, Claude { config: &cfg, accounts: &accounts, vibe: &ready_usd })
                .iter()
                .find(|s| s.pool_id == "vibe")
                .unwrap()
                .signed_out
        );
        let (lines, raw) =
            answer(&state, now, Claude { config: &cfg, accounts: &accounts, vibe: &ready_usd }, &[pv_usd]);
        assert!(lines.iter().any(|l| l.starts_with("vibe month: 25% used")), "{lines:?}");
        assert!(raw[0].length_ms.is_some());

        // EUR 255 matches USD 300; unsupported/missing currency keep amount without rate; stale/expired/PAYG drop budget.
        let ready_eur =
            mork_types::usage::VibePoolStatus::ready_with(id.clone(), "stamp", budget(255.0, Some("EUR"), reset, now));
        let pv_eur = pools(&state, now, Claude { config: &cfg, accounts: &accounts, vibe: &ready_eur })
            .into_iter()
            .find(|p| p.id == "vibe")
            .unwrap();
        assert!((pv_eur.vibe_budget.unwrap().points_per_dollar.unwrap() - 1.0 / 3.0).abs() < 1e-12);
        assert_eq!(pv_eur.vibe_issue, None);

        let ready_gbp =
            mork_types::usage::VibePoolStatus::ready_with(id.clone(), "stamp", budget(300.0, Some("GBP"), reset, now));
        let pv_gbp = pools(&state, now, Claude { config: &cfg, accounts: &accounts, vibe: &ready_gbp })
            .into_iter()
            .find(|p| p.id == "vibe")
            .unwrap();
        assert_eq!(
            pv_gbp.vibe_budget.as_ref().map(|b| (b.amount, b.currency.as_deref(), b.points_per_dollar)),
            Some((300.0, Some("GBP"), None))
        );
        assert_eq!(pv_gbp.vibe_issue.as_deref(), Some("Vibe billing currency GBP is unsupported"));

        let ready_none =
            mork_types::usage::VibePoolStatus::ready_with(id.clone(), "stamp", budget(300.0, None, reset, now));
        let pv_none = pools(&state, now, Claude { config: &cfg, accounts: &accounts, vibe: &ready_none })
            .into_iter()
            .find(|p| p.id == "vibe")
            .unwrap();
        assert_eq!(
            pv_none.vibe_budget.as_ref().map(|b| (b.amount, b.currency.as_deref(), b.points_per_dollar)),
            Some((300.0, None, None))
        );
        assert_eq!(pv_none.vibe_issue.as_deref(), Some("Vibe billing currency is missing"));

        let stale = mork_types::usage::VibePoolStatus::ready_with(
            id.clone(),
            "stamp",
            budget(300.0, Some("USD"), reset, now - 10 * 60_000 - 1),
        );
        let pv_stale = pools(&state, now, Claude { config: &cfg, accounts: &accounts, vibe: &stale })
            .into_iter()
            .find(|p| p.id == "vibe")
            .unwrap();
        assert!(pv_stale.vibe_budget.is_none() && pv_stale.vibe_issue.as_deref().unwrap().contains("stale"));

        let expired =
            mork_types::usage::VibePoolStatus::ready_with(id.clone(), "stamp", budget(300.0, Some("USD"), now, now));
        let pv_exp = pools(&state, now, Claude { config: &cfg, accounts: &accounts, vibe: &expired })
            .into_iter()
            .find(|p| p.id == "vibe")
            .unwrap();
        assert!(pv_exp.vibe_budget.is_none() && pv_exp.vibe_issue.as_deref().unwrap().contains("reset_at"));

        let payg = mork_types::usage::VibePoolStatus {
            auth: VibeAuth::PaygBlocked,
            detail: Some("Mistral Vibe PAYG is enabled; disable PAYG to use Pro quota".into()),
            ..ready_usd
        };
        let pv_payg = pools(&state, now, Claude { config: &cfg, accounts: &accounts, vibe: &payg })
            .into_iter()
            .find(|p| p.id == "vibe")
            .unwrap();
        assert!(pv_payg.vibe_budget.is_none() && pv_payg.vibe_issue.as_deref().unwrap().contains("PAYG"));
    }
}

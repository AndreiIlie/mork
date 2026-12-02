use mork_core::agents::{resets, usage::pace_to};
use mork_core::state::State;
use mork_types::config::{Cli, MODEL_CATALOG, agy_bucket};
use mork_types::usage::{Account, Limit, LimitView, pool_name};
use mork_types::view::{PoolView, Share};

use crate::claude_accounts::Accounts;
use crate::cli::limits::ACCOUNT;
use mork_types::usage::{length_ms, short_name};

struct Reading<'a> {
    limit: &'a Limit,
    name: String,
    window: String,
    reset_ms: Option<i64>,
    prediction: Option<i64>,
    stale: bool,
    signed_out: bool,
    pace: Option<(u32, u64)>,
}

fn readings<'a>(state: &'a State, now: i64, accounts: &Accounts) -> Vec<Reading<'a>> {
    let active = accounts.live.as_ref();
    let saved = &accounts.saved;
    let mut out: Vec<_> = state
        .limits
        .values()
        .filter(|l| {
            l.cli != Cli::Claude
                || l.account.as_ref().is_some_and(|account| {
                    active.is_some_and(|live| live.id == account.id)
                        || saved.values().any(|saved| saved.id == account.id)
                })
        })
        .map(|l| {
            let name = l.account.as_ref().map_or_else(|| l.pool_name(), |a| claude_name(accounts, a));
            let reset_ms = l.reset_ms();
            let stale = l.expired(now);
            let signed_out = l.cli == Cli::Claude && l.account.as_ref().map(|a| &a.id) != active.map(|a| &a.id);
            let window = short_name(&l.window);
            let weekly = window == "fable" || window.starts_with("week");
            let prediction = weekly.then(|| resets::predicted(state, &l.pool_key(), now)).flatten();
            let pace = (!stale).then(|| pace_to(l, prediction)).flatten();
            Reading { limit: l, name, window, reset_ms, prediction, stale, signed_out, pace }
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
            r.signed_out,
            r.limit.cli.as_str(),
            agy_3p,
            r.name.clone(),
            r.limit.account.as_ref().map(|a| a.id.clone()),
            r.limit.bucket != ACCOUNT,
            window,
        )
    });
    out
}

fn claude_name(accounts: &Accounts, account: &Account) -> String {
    let saved = accounts.saved.iter().find(|(_, saved)| saved.id == account.id);
    if let Some(header) = saved.and_then(|(name, _)| accounts.header(name)) {
        return header.to_owned();
    }
    let plan = &accounts.live.as_ref().filter(|live| live.id == account.id).unwrap_or(account).plan;
    let base = format!("claude {plan}");
    let taken = |name: &str| accounts.saved.keys().any(|saved| accounts.header(saved) == Some(name));
    if saved.is_some() || !taken(&base) {
        return base;
    }
    // A collision keeps the saved account's name so its stance command still selects that account.
    let mut name = format!("{base} (live)");
    for number in 2..=accounts.saved.len() + 1 {
        if !taken(&name) {
            break;
        }
        name = format!("{base} (live) {number}");
    }
    name
}

fn pool(r: &Reading<'_>) -> bool {
    match r.limit.cli {
        Cli::Claude => r.limit.bucket == ACCOUNT && ["5h", "week", "fable"].contains(&r.window.as_str()),
        Cli::Codex => r.limit.bucket == ACCOUNT && r.window == "week",
        Cli::Agy => {
            [ACCOUNT, mork_types::config::AGY_3P_BUCKET].contains(&r.limit.bucket.as_str())
                && ["5h", "week"].contains(&r.window.as_str())
        }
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

pub(super) fn shares(state: &State, now: i64, accounts: &Accounts) -> Vec<Share> {
    readings(state, now, accounts)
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
                early_reset_ms: r.prediction,
                ends_percent: r.pace.map(|(_, end)| end),
                signed_out: r.signed_out,
                switch_account: r.limit.account.as_ref().filter(|_| r.signed_out).and_then(|account| {
                    accounts.saved.iter().find(|(_, saved)| saved.id == account.id).map(|(name, _)| name.clone())
                }),
                read_ago: r.signed_out.then(|| age(now.saturating_sub(seen.unwrap_or(r.limit.seen_ms)))),
            }
        })
        .collect()
}

// A pool Usage lists: its name, the key its stance is held under, and whether no window of it has a reading.
struct PoolRef {
    name: String,
    key: String,
    unread: bool,
}

// Pools with a reading in Usage's order, then those that gave none: the live and saved
// Claude accounts, and the catalog's other pools.
fn pool_refs(state: &State, now: i64, accounts: &Accounts) -> Vec<PoolRef> {
    let mut out: Vec<PoolRef> = Vec::new();
    let read = readings(state, now, accounts);
    let shown = read.iter().filter(|r| pool(r) && (r.limit.percent.is_some() || r.limit.reached));
    let claude = accounts.live.iter().chain(accounts.saved.values());
    let others = MODEL_CATALOG.iter().filter(|(cli, _, _)| *cli != Cli::Claude);
    let unread = claude
        .map(|a| (claude_name(accounts, a), mork_types::usage::pool_key(Cli::Claude, "account", Some(&a.id))))
        .chain(others.map(|&(cli, model, _)| {
            let name = pool_name(cli, agy_bucket(model));
            (name.clone(), name)
        }));
    let listed = shown.map(|r| (r.name.clone(), r.limit.pool_key(), false)).chain(unread.map(|(n, k)| (n, k, true)));
    for (name, key, unread) in listed {
        if !out.iter().any(|p| p.key == key) {
            out.push(PoolRef { name, key, unread });
        }
    }
    out
}

/// Every pool with the stance in force on it, for the screen and the `usage` answer.
pub(super) fn pools(state: &State, now: i64, accounts: &Accounts) -> Vec<PoolView> {
    let held = |key: &str| state.stances.get(key).filter(|h| h.in_force(now));
    pool_refs(state, now, accounts)
        .into_iter()
        .map(|p| {
            let held = held(&p.key);
            let reset_ms = mork_core::agents::stance::weekly_reset(state, &p.key, now);
            PoolView {
                early_reset_ms: resets::manual(state, &p.key, now),
                feed_reset: resets::feed(state, &p.key, now).cloned(),
                can_reset: resets::supported(&p.key),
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
pub(super) fn pool_key(state: &State, now: i64, accounts: &Accounts, selector: &str) -> Result<String, String> {
    let all = pool_refs(state, now, accounts);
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

pub(super) fn week_pools(state: &State, now: i64, accounts: &Accounts) -> Vec<mork_core::views::burn::WeekPool> {
    readings(state, now, accounts)
        .into_iter()
        .filter(|r| pool(r) && r.window == "week")
        .map(|r| mork_core::views::burn::WeekPool {
            id: r.limit.pool_key(),
            name: r.name,
            cli: r.limit.cli,
            bucket: r.limit.bucket.clone(),
            percent: r.limit.percent,
            reached: r.limit.reached,
            stale: r.stale,
            signed_out: r.signed_out,
            reset_ms: r.reset_ms,
            length_ms: length_ms(&r.limit.window),
        })
        .collect()
}

pub(super) fn answer(
    state: &State,
    now: i64,
    accounts: &Accounts,
    pools: &[PoolView],
) -> (Vec<String>, Vec<LimitView>) {
    let readings = readings(state, now, accounts);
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
                Cli::Agy => "agy's limits read (/usage)",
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
                length_ms: length_ms(&l.window),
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
        let period = if r.window == "5h" { "window" } else { "week" };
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

    fn key(state: &State, accounts: &Accounts, name: &str) -> Result<String, String> {
        pool_key(state, 1, accounts, name)
    }

    #[test]
    fn usage_identifies_manual_and_provider_dates_and_an_unread_prediction() {
        use mork_types::usage::{ResetEntry, ResetSource::Feed, ResetSource::Manual};
        let mut state = State::default();
        let accounts = Accounts::default();
        let now = 1_800_000_000_000;
        let first = now + 3_600_000;
        let later = first + 86_400_000;
        state.pool_resets.insert(("codex".into(), Manual), ResetEntry { at_ms: later, note: None, url: None });
        let (lines, _) = answer(&state, now, &accounts, &pools(&state, now, &accounts));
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
        let (lines, raw) = answer(&state, now, &accounts, &pools(&state, now, &accounts));
        assert!(lines.iter().any(|l| l == "codex: early reset in 1d, next weekly reset in 1h"));
        assert_eq!(raw[0].resets_at, Some(first));
        let shares = shares(&state, now, &accounts);
        assert_eq!((shares[0].early_reset_ms, shares[0].reset_ms), (Some(later), Some(first)));
        assert!(lines.iter().all(|l| !l.contains("announced")));
        let between = first + 3_600_000;
        let entry = ResetEntry { at_ms: between, note: Some("banked: x".into()), url: None };
        state.pool_resets.insert(("codex".into(), Feed), entry.clone());
        let views = pools(&state, now, &accounts);
        let codex = views.iter().find(|p| p.id == "codex").unwrap();
        assert_eq!((codex.early_reset_ms, codex.feed_reset.as_ref()), (Some(later), Some(&entry)));
        let (lines, _) = answer(&state, now, &accounts, &views);
        assert!(lines.iter().any(|l| l == "codex: announced reset in 2h, next weekly reset in 1h — banked: x"));
        assert_eq!(super::shares(&state, now, &accounts)[0].early_reset_ms, Some(between));
        let gone = pools(&state, between, &accounts);
        assert!(gone.iter().all(|p| p.feed_reset.is_none()));
        assert!(answer(&state, between, &accounts, &gone).0.iter().all(|l| !l.contains("announced")));
        assert!(
            answer(&state, later, &accounts, &pools(&state, later, &accounts))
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
        let accounts = Accounts::default();
        let (lines, _) = answer(&state, now, &accounts, &pools(&state, now, &accounts));
        let line = "codex week: 20% used, 25% of the week gone: ends near 80%, resets in 18h";
        assert!(lines.iter().any(|l| l == line), "{lines:?}");
        assert_eq!(shares(&state, now, &accounts)[0].ends_percent, Some(80));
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
        let mut accounts = Accounts::default();
        accounts.live = Some(Account { id: "a1".into(), plan: "max".into() });
        accounts.saved.insert("work".into(), Account { id: "a2".into(), plan: "team".into() });
        assert_eq!(key(&state, &accounts, "codex").unwrap(), "codex");
        assert_eq!(key(&state, &accounts, "claude max").unwrap(), "claude a1");
        assert_eq!(key(&state, &accounts, "claude team").unwrap(), "claude a2");
        assert_eq!(key(&state, &accounts, "agy 3p").unwrap(), "agy 3p");
        assert!(pools(&state, 1, &accounts).iter().any(|p| p.id == "agy 3p" && p.unread));
        let unknown = key(&state, &accounts, "other").unwrap_err();
        assert_eq!(unknown, "no pool named `other`; Usage shows: codex, claude max, claude team, agy gemini, agy 3p");
        accounts.saved.insert("old".into(), Account { id: "a3".into(), plan: "max".into() });
        assert!(key(&state, &accounts, "claude max").unwrap_err().contains("more than one pool"));
    }

    #[test]
    fn only_claude_and_codex_pools_offer_an_early_reset() {
        let mut accounts = Accounts::default();
        accounts.live = Some(Account { id: "a1".into(), plan: "max".into() });
        let offered: std::collections::BTreeMap<String, bool> =
            pools(&State::default(), 1, &accounts).into_iter().map(|p| (p.id, p.can_reset)).collect();
        let expected = [("claude a1", true), ("codex", true), ("agy gemini", false), ("agy 3p", false)];
        assert_eq!(offered, expected.map(|(id, can)| (id.to_owned(), can)).into());
    }

    #[test]
    fn a_colliding_live_claude_name_keeps_its_own_pool_id_and_stance() {
        use mork_types::usage::{Held, Stance};
        use serde_json::json;

        let home = std::env::temp_dir().join(crate::random::uuid().unwrap());
        let saved = home.join(".claude/accounts");
        std::fs::create_dir_all(&saved).unwrap();
        let login = |id: &str| {
            json!({"oauthAccount": {"accountUuid": id, "organizationUuid": "org", "organizationType": "claude_max"}})
                .to_string()
        };
        std::fs::write(home.join(".claude.json"), login("live")).unwrap();
        let configured = [("work", "claude max"), ("other", "claude max (live)"), ("alias", "claude org/live")];
        for (saved_name, _) in configured {
            std::fs::write(saved.join(format!("{saved_name}.claude.json")), login(saved_name)).unwrap();
        }
        let accounts = Accounts::read(&home, configured.map(|(n, h)| (n.into(), h.into())).into());
        std::fs::remove_dir_all(home).unwrap();

        let mut state = State::default();
        let week = Limit {
            cli: Cli::Claude,
            account: accounts.live.clone(),
            bucket: ACCOUNT.into(),
            window: "week".into(),
            percent: Some(5),
            resets_at: Some(2_000_000_000),
            reached: false,
            seen_ms: 1,
        };
        let live = week.pool_key();
        state.limits.insert(week.key(), week);
        let work = "claude org/work";
        for (pool, stance) in [(live.as_str(), Stance::Save), (work, Stance::Burn)] {
            state.stances.insert(pool.into(), Held { pool: pool.into(), stance, until_ms: None });
        }

        let all = pools(&state, 1, &accounts);
        let live_view = all.iter().find(|p| p.id == live).unwrap();
        assert_eq!(live_view.name, "claude max (live) 2");
        assert_eq!((live_view.stance, live_view.unread), (Some(Stance::Save), false));
        let work_view = all.iter().find(|p| p.id == work).unwrap();
        assert_eq!(work_view.name, "claude max");
        assert_eq!((work_view.stance, work_view.unread, work_view.reset_ms), (Some(Stance::Burn), true, None));

        let shares = shares(&state, 1, &accounts);
        assert_eq!(
            (&shares[0].pool_id, &shares[0].cli, shares[0].reset_ms),
            (&live, &live_view.name, live_view.reset_ms)
        );
        for (name, expected) in [(&live_view.name[..], live.as_str()), (&work_view.name, work), (&live, live.as_str())]
        {
            assert_eq!(key(&state, &accounts, name).unwrap(), expected);
        }
    }
}

//! Quota headroom for the pools a seat can use.

use std::collections::BTreeMap;

use mork_types::config::{Cli, Config, ReviewKind, Wall, agy_bucket, bench};
use mork_types::state::{Agent, AgentStatus, MessageKind, PoolWait, Sender};
use mork_types::usage::{
    ClaudeAccountStatus, ClaudeAuth, LIMIT_WINDOW, Limit, Stance, length_ms, pool_key, short_name,
};
use serde_json::json;

use super::resets;
use super::usage::{burn_rate, five_hour_normal, pace};
use crate::decide::Ctx;
use crate::post::Poster;
use crate::state::{Change, State};

// An unwalled Claude seat's deny list exists only in Claude Code. Agy relies on its wall.
pub(crate) fn walls_kept(wall: Wall, seat: &str, review: Option<ReviewKind>, cli: Cli) -> bool {
    let claude_only = matches!(seat, "foreman" | "echo")
        || matches!(seat, "reviewer" | "review-foreman") && review != Some(ReviewKind::Outside);
    wall != Wall::None || cli == Cli::Claude || cli == Cli::Codex && !claude_only
}

pub(crate) fn open(state: &State, ctx: Ctx<'_>, cli: Cli, account: Option<&str>, model: &str) -> bool {
    quote(state, ctx, account, cli, model, &Reservations::default(), None).open
}

/// Whether a configured Claude pool is authenticated and not marked expired for its current credential stamp.
pub fn claude_auth_ok(state: &State, ctx: Ctx<'_>, name: &str) -> bool {
    claude_auth(state, ctx.config, ctx.claude_accounts, name) == ClaudeAuth::Ready
}

// A Claude pair needs its pool's login ready; Vibe needs verified Pro/PAYG-off eligibility; other CLIs sign in outside.
pub(crate) fn sign_in_blocked(state: &State, ctx: Ctx<'_>, cli: Cli, account: Option<&str>) -> bool {
    match cli {
        Cli::Claude => account.is_none_or(|name| !claude_auth_ok(state, ctx, name)),
        Cli::Vibe => !super::vibe_quota::auth_ok(ctx.vibe_status),
        Cli::Codex | Cli::Agy => false,
    }
}

/// A Claude pool's login as routing sees it: a ready login whose current stamp failed is expired, and a pool
/// the configuration or the login reader doesn't know is missing.
pub fn claude_auth(
    state: &State,
    config: &Config,
    statuses: &BTreeMap<String, ClaudeAccountStatus>,
    name: &str,
) -> ClaudeAuth {
    let Some(status) = statuses.get(name).filter(|_| config.claude_pool(name).is_some()) else {
        return ClaudeAuth::Missing;
    };
    if status.auth == ClaudeAuth::Ready && stamp_expired(state, name, status.stamp.as_deref()) {
        return ClaudeAuth::Expired;
    }
    status.auth
}

fn stamp_expired(state: &State, name: &str, stamp: Option<&str>) -> bool {
    state.auth_expired.get(name).is_some_and(|failed| failed == stamp.unwrap_or(""))
}

// A seat waiting on an expired Claude pool's sign-in has no deadline: new credentials wake it.
pub(crate) const AUTH_WAIT: i64 = i64::MAX;

// Holds a seat on a Claude pool until its credentials change.
pub(crate) fn wait_for_sign_in(a: &mut Agent, pool: String, now: i64) {
    a.not_before = Some(AUTH_WAIT);
    a.status = AgentStatus::Waiting { until: now, pool: Some(PoolWait { pool, since_ms: now, retry_ms: None }) };
}

// Marks a Claude pool auth-expired for the credentials its turn launched on, notifying main once per failed stamp.
// None when they changed since, or were unknown at launch: the turn just runs again on the current ones.
pub(crate) fn mark_auth_expired(
    p: &mut Poster<'_>,
    ctx: Ctx<'_>,
    account: &str,
    launched: Option<&str>,
) -> Option<String> {
    let pool = pool_key(Cli::Claude, "account", Some(account));
    let current = ctx.claude_accounts.get(account).and_then(|s| s.stamp.as_deref());
    if launched != current {
        return None;
    }
    let stamp = current.unwrap_or("").to_owned();
    let recorded = p.state.auth_expired.get(account).is_some_and(|s| *s == stamp)
        || p.other
            .iter()
            .any(|c| matches!(c, Change::PutAuthExpired { account: a, stamp: s } if a == account && *s == stamp));
    if !recorded {
        p.other.push(Change::PutAuthExpired { account: account.to_owned(), stamp });
        p.journal("auth.expired", None, json!({"account": account, "pool": pool}));
        let label = ctx.config.pool_label(account);
        let text = format!(
            "Claude pool `{label}` (`{account}`) needs re-authentication: run `mork login claude {account}`. The pool stays closed until its credentials refresh. Engine-chosen seats wait if they have no eligible pair."
        );
        p.post(crate::messages::places::MAIN, Sender::Engine, Some("operator"), MessageKind::Engine, "", &text);
    }
    Some(pool)
}

// Clears stored auth-expired stamps once credentials change on disk (or the pool is removed) and wakes waiting seats.
pub(crate) fn clear_refreshed_auth(p: &mut Poster<'_>, ctx: Ctx<'_>) {
    let stale: Vec<(String, bool)> =
        p.state
            .auth_expired
            .iter()
            .filter_map(|(account, failed)| {
                if ctx.config.claude_pool(account).is_none() {
                    return Some((account.clone(), false));
                }
                let refreshed = ctx.claude_accounts.get(account).is_some_and(|s| {
                    s.auth == ClaudeAuth::Ready && s.stamp.as_deref().unwrap_or("") != failed.as_str()
                });
                refreshed.then(|| (account.clone(), true))
            })
            .collect();
    for (account, wake) in stale {
        p.other.push(Change::ClearAuthExpired { account: account.clone() });
        if !wake {
            continue;
        }
        let pool = pool_key(Cli::Claude, "account", Some(&account));
        wake_auth_pool(p, &pool);
    }
    if super::vibe_quota::auth_ok(ctx.vibe_status) {
        wake_auth_pool(p, "vibe");
    }
}

fn wake_auth_pool(p: &mut Poster<'_>, pool: &str) {
    // A quota wait on the same pool keeps its reset.
    let waiting = p.agents_where(|a| {
        a.not_before == Some(AUTH_WAIT)
            && matches!(&a.status, AgentStatus::Waiting { pool: Some(w), .. } if w.pool == pool)
    });
    for mut a in waiting {
        a.status = AgentStatus::Idle;
        a.not_before = None;
        p.put_agent(a);
    }
}

pub(super) const POLLED_MAX_AGE: i64 = 10 * 60_000;
const UNTOUCHED_SPARE: u32 = 50;
// The fastest a pool is taken to spend, in normal weekly paces: quota it can't finish by the deadline is stranded.
const SPEND_PACE: f64 = 2.0;

#[derive(Debug, Default, Clone)]
pub struct Reservations(pub BTreeMap<String, (Cli, Option<String>, String, f64)>);

// The points live seats hold against each of a pair's windows.
#[derive(Clone, Copy)]
struct Held {
    account: f64,
    fable: f64,
    five_hour: f64,
}

impl Reservations {
    // The points held against a pair's account week and five-hour window, all its pool's seats at the pool's rate for
    // each, and against Claude Fable's own week, its Fable seats on that same account at the account's Fable rate.
    fn points(&self, ctx: Ctx<'_>, cli: Cli, account: Option<&str>, model: &str) -> Held {
        let bucket = bucket(cli, model);
        let period = super::vibe_quota::period_rate(ctx, cli, bucket, account).unwrap_or(0.0);
        let mut total = 0.0;
        let mut fable = 0.0;
        for (vendor, acc, m, amount) in self.0.values() {
            if *vendor == cli && (cli != Cli::Claude || acc.as_deref() == account) && self::bucket(cli, m) == bucket {
                total += amount;
                if m.contains("fable") {
                    fable += amount;
                }
            }
        }
        let special = if cli == Cli::Claude && model.contains("fable") {
            fable * ctx.config.pool_points_per_dollar(cli, "fable", account).unwrap_or(0.0)
        } else {
            0.0
        };
        let five_hour = total * ctx.config.pool_five_hour_points_per_dollar(cli, bucket, account).unwrap_or(0.0);
        Held { account: total * period, fable: special, five_hour }
    }
}

fn bucket(cli: Cli, model: &str) -> &'static str {
    if cli == Cli::Agy { agy_bucket(model) } else { "account" }
}

pub(crate) fn pool(cli: Cli, model: &str, account: Option<&str>) -> String {
    pool_key(cli, bucket(cli, model), account)
}

/// Quota points a pair burns per API dollar: Claude Fable at its own week's rate; Vibe from verified billing.
pub(crate) fn points_per_dollar(ctx: Ctx<'_>, cli: Cli, account: Option<&str>, model: &str) -> Option<f64> {
    let bucket = if cli == Cli::Claude && model.contains("fable") { "fable" } else { bucket(cli, model) };
    super::vibe_quota::period_rate(ctx, cli, bucket, account)
}

#[derive(Debug, Clone, Copy)]
pub struct Quote {
    pub spare: u32,
    pub open: bool,
    pub(crate) closed_only_on_five_hour: bool,
    /// A window it reads is reached and unexpired: a running engine choice on it is chosen again (fac-835).
    pub reached: bool,
    /// A Claude pool is missing, duplicate, unconfigured, or expired on its current credentials (fac-856).
    pub auth_blocked: bool,
    /// The Claude model is excluded on this account or closed by a credit rejection.
    pub pair_blocked: bool,
    /// Its bounded pace weighed by its stance, or fixed at 0.2 for burn.
    pub factor: f64,
    pub stance: Option<Stance>,
}

pub fn quote(
    state: &State,
    ctx: Ctx<'_>,
    account: Option<&str>,
    cli: Cli,
    model: &str,
    reservations: &Reservations,
    retry: Option<i64>,
) -> Quote {
    let held = reservations.points(ctx, cli, account, model);
    let key = pool(cli, model, account);
    let prediction = resets::predicted(state, &key, ctx.now);
    let retry = retry.max(resets::claude_cutoff(state, &key, ctx.now));
    let auth_blocked = sign_in_blocked(state, ctx, cli, account);
    let pair_blocked =
        cli == Cli::Claude && account.is_some_and(|name| super::credits::blocked(state, ctx, name, model));
    let normal = five_hour_normal(ctx.config, cli, bucket(cli, model), account);
    let Gate { mut spare, shut, gap, short, short_closed, reached, weeks, auth_blocked: gate_auth } =
        gate(&state.limits, ctx.now, account, cli, model, ctx.vibe_status, auth_blocked, prediction, retry, normal);
    let auth_blocked = auth_blocked || gate_auth;
    let stance = state.stances.get(&key).filter(|h| h.in_force(ctx.now)).map(|h| h.stance);
    let mut open = !shut && !gap;
    match stance {
        Some(Stance::Skip) => open = false,
        Some(Stance::Save) => spare = bench::SAVE_SPARE,
        Some(Stance::Burn) => {
            spare = bench::BURN_SPARE;
            open = !shut;
        }
        None => {}
    }
    let pace = factor(&weeks, held);
    let factor = match stance {
        Some(Stance::Burn) => bench::BURN_FACTOR,
        Some(Stance::Save) => pace * 2.0,
        _ => pace,
    };
    let cap = if cli == Cli::Vibe {
        let used = weeks.first().map_or(100, |w| match w {
            Week::Pace { burn, .. } => burn.used,
            Week::Fresh | Week::FiveHour(_) => 100,
        });
        (100.0 - f64::from(used) - held.account).clamp(0.0, 100.0) as u32
    } else {
        let ceiling = f64::from(bench::SHORT_CEILING);
        ((ceiling - f64::from(short) - held.five_hour) * 100.0 / ceiling).clamp(0.0, 100.0) as u32
    };
    let open = open && !pair_blocked;
    Quote {
        spare: spare.min(cap),
        open: open && !short_closed,
        closed_only_on_five_hour: open && short_closed,
        reached,
        auth_blocked,
        pair_blocked,
        factor,
        stance,
    }
}

// The tightest window governs: burn rate over the rate its quota left after reservations allows. A week's is 1
// unpaced, and never below 1 until even SPEND_PACE can't spend that quota in time; a five-hour window has no floor.
fn factor(weeks: &[Week], held: Held) -> f64 {
    let paced = |burn: Burn, reserved: f64, floor: bool| {
        let quota = (100.0 - f64::from(burn.used) - reserved) / 100.0;
        if quota <= 0.0 {
            return bench::FACTOR_CEILING;
        }
        let stranded = if floor { (SPEND_PACE * burn.time / quota).min(1.0) } else { 0.0 };
        (burn.rate * burn.time / quota).max(stranded)
    };
    let factor = |w: &Week| match *w {
        Week::Fresh => 1.0,
        Week::Pace { burn, fable } => paced(burn, if fable { held.fable } else { held.account }, true),
        Week::FiveHour(burn) => paced(burn, held.five_hour, false),
    };
    weeks.iter().map(factor).reduce(f64::max).map_or(1.0, |f| f.clamp(bench::FACTOR_FLOOR, bench::FACTOR_CEILING))
}

// A reached window or auth block always closes the pool. Burn can open it when a required weekly reading is missing.
struct Gate {
    spare: u32,
    shut: bool,
    gap: bool,
    short: u32,
    short_closed: bool,
    reached: bool,
    weeks: Vec<Week>,
    auth_blocked: bool,
}

// why: pure helper threading quota gate inputs without allocating an intermediate context struct.
#[allow(clippy::too_many_arguments)]
fn gate(
    limits: &BTreeMap<String, Limit>,
    now: i64,
    account: Option<&str>,
    cli: Cli,
    model: &str,
    vibe_status: &mork_types::usage::VibePoolStatus,
    auth_blocked: bool,
    prediction: Option<i64>,
    retry: Option<i64>,
    normal: Option<f64>,
) -> Gate {
    if cli == Cli::Vibe {
        let v = super::vibe_quota::gate(limits, now, vibe_status, retry);
        let weeks = v.burn.map(|burn| Week::Pace { burn, fable: false });
        return Gate {
            spare: v.spare,
            shut: v.shut,
            gap: v.gap,
            short: 0,
            short_closed: false,
            reached: v.reached,
            weeks: weeks.into_iter().collect(),
            auth_blocked: v.auth_blocked,
        };
    }
    let bucket = bucket(cli, model);
    let rows = limits
        .values()
        .filter(|l| l.cli == cli && (cli != Cli::Claude || l.account.as_ref().map(|a| a.id.as_str()) == account));
    let old_rejection = |l: &Limit| l.reached && retry.is_some_and(|at| l.seen_ms < at);
    let required = |name, unread| {
        let Some(row) = rows.clone().find(|l| l.bucket == bucket && short_name(&l.window) == name) else {
            return unread;
        };
        if old_rejection(row) { Some(Weekly { spare: 0, left: None }) } else { weekly(row, now, prediction) }
    };
    let fable = cli == Cli::Claude && model.contains("fable");
    let mut gate = Gate {
        spare: 100,
        shut: auth_blocked,
        gap: false,
        short: 0,
        short_closed: false,
        reached: false,
        weeks: Vec::new(),
        auth_blocked: false,
    };
    let has_week = rows
        .clone()
        .any(|l| l.bucket == bucket && short_name(&l.window) == "week" && (l.percent.is_some() || l.reached));
    // Signed-in Claude pools have no background poller, so unread weekly windows start at neutral pace and zero spare.
    let neutral_week = || Some(Weekly { spare: 0, left: None });
    let week = if cli == Cli::Claude && !auth_blocked && !has_week { neutral_week() } else { required("week", None) };
    gate.constrain(week, false);
    if fable {
        let unread = if auth_blocked { None } else { neutral_week() };
        gate.constrain(required("fable", unread), true);
    }
    for row in rows.filter(|l| !old_rejection(l)) {
        gate.read(row, now, cli, model, prediction);
        if row.bucket == bucket && short_name(&row.window) == "5h" {
            gate.weeks.extend(five_hour(row, now, normal));
        }
    }
    gate
}

impl Gate {
    fn constrain(&mut self, week: Option<Weekly>, fable: bool) {
        self.gap |= week.is_none();
        self.spare = self.spare.min(week.as_ref().map_or(0, |w| w.spare));
        let left = week.and_then(|w| w.left);
        self.weeks.push(left.map_or(Week::Fresh, |burn| Week::Pace { burn, fable }));
    }

    fn read(&mut self, row: &Limit, now: i64, cli: Cli, model: &str, prediction: Option<i64>) {
        let bucket = bucket(cli, model);
        let fable = cli == Cli::Claude && model.contains("fable");
        let name = short_name(&row.window);
        let expired = row.expired(now);
        let specific = match cli {
            Cli::Claude => name.strip_prefix("week ").is_some_and(|suffix| model.contains(suffix)),
            Cli::Codex => row.bucket == model,
            Cli::Agy | Cli::Vibe => false,
        };
        if name == LIMIT_WINDOW && row.bucket == bucket {
            self.closes(row.reached && !expired);
        } else if name == "5h" && (row.bucket == bucket || specific) {
            if !expired {
                self.short = self.short.max(row.percent.unwrap_or_default());
                self.short_closed |= self.short > bench::SHORT_CEILING || row.reached;
                self.reached |= row.reached;
            }
        } else if specific || row.bucket == bucket && (name == "week" || fable && name == "fable") {
            if !expired && row.reached {
                self.closes(true);
                self.spare = 0;
            }
            if specific && name.starts_with("week") && (!expired || cli == Cli::Claude) {
                self.constrain(weekly(row, now, prediction), false);
            }
        }
    }

    fn closes(&mut self, reached: bool) {
        self.shut |= reached;
        self.reached |= reached;
    }
}

struct Weekly {
    spare: u32,
    left: Option<Burn>,
}

// A window's pace, independent of spare: time left before its deadline and burn rate, per window, and percent used.
#[derive(Clone, Copy)]
pub(super) struct Burn {
    pub(super) time: f64,
    pub(super) rate: f64,
    pub(super) used: u32,
}

// A window the quota factor reads: a week's pace, Fable's own week's apart, a fresh week, or the five-hour window's.
#[derive(Clone, Copy)]
enum Week {
    Pace { burn: Burn, fable: bool },
    Fresh,
    FiveHour(Burn),
}

// The pool's own five-hour window at the decision, its burn seeded at `normal`: one past its reset is fresh, nothing
// used and its whole length left, so reservations still weigh on it. None without a usable share.
fn five_hour(row: &Limit, now: i64, normal: Option<f64>) -> Option<Week> {
    let normal = normal?;
    if row.expired(now) {
        return Some(Week::FiveHour(Burn { time: 1.0, rate: normal, used: 0 }));
    }
    if row.cli != Cli::Claude && now.saturating_sub(row.seen_ms) > POLLED_MAX_AGE {
        return None;
    }
    let (used, reset, length) = (row.percent?, row.reset_ms()?, length_ms(&row.window)?);
    let rate = burn_rate(row.seen_ms, used, Some(reset), length, normal);
    Some(Week::FiveHour(Burn { time: (reset - now) as f64 / length as f64, rate, used }))
}

fn weekly(row: &Limit, now: i64, prediction: Option<i64>) -> Option<Weekly> {
    if row.cli == Cli::Claude && row.expired(now) {
        // The reset lifts the old gate, but only a new reading can show spare in the new week.
        return Some(Weekly { spare: 0, left: None });
    }
    if row.cli != Cli::Claude && now.saturating_sub(row.seen_ms) > POLLED_MAX_AGE {
        return None;
    }
    let reported = row.reset_ms();
    let untouched =
        row.cli != Cli::Claude && !row.reached && row.percent == Some(0) && reported.is_none_or(|at| at <= now);
    let Some(reset) = resets::effective(reported, prediction, now) else {
        return untouched.then_some(Weekly { spare: UNTOUCHED_SPARE, left: None });
    };
    let length = length_ms(&row.window)?;
    let used = row.percent?;
    let (projected, burn) = period_pace(row, now, used, reset, reported, length, prediction);
    let spare = match projected {
        Some(s) => s,
        None if untouched => UNTOUCHED_SPARE,
        None if prediction.is_some() && !row.expired(now) => 0,
        None => return None,
    };
    Some(Weekly { spare, left: Some(burn) })
}

// Shared projected-spare and burn-rate calculation for weekly and Vibe monthly windows.
pub(super) fn period_pace(
    row: &Limit,
    now: i64,
    used: u32,
    reset: i64,
    reported: Option<i64>,
    length: i64,
    prediction: Option<i64>,
) -> (Option<u32>, Burn) {
    let spare = super::usage::pace_to(row, prediction).zip(pace(Some(0), reported, Some(length), now)).and_then(
        |((_, end), (gone, _))| u32::try_from((100_u64.saturating_sub(end) * u64::from(gone) + 50) / 100).ok(),
    );
    let rate = burn_rate(row.seen_ms, used, reported.filter(|at| *at > now), length, 1.0);
    (spare, Burn { time: (reset - now) as f64 / length as f64, rate, used })
}

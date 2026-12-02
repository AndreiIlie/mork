//! Quota headroom for the pools a seat can use.

use super::{resets, usage::pace};
use crate::decide::Ctx;
use crate::state::State;
use mork_types::config::{Cli, ReviewKind, Wall, agy_bucket, bench};
use mork_types::usage::{LIMIT_WINDOW, Limit, Stance, length_ms, pool_key, short_name};
use std::collections::BTreeMap;

// An unwalled Claude seat's deny list exists only in Claude Code. Agy relies on its wall.
pub(crate) fn walls_kept(wall: Wall, seat: &str, review: Option<ReviewKind>, cli: Cli) -> bool {
    let claude_only = matches!(seat, "foreman" | "echo")
        || matches!(seat, "reviewer" | "review-foreman") && review != Some(ReviewKind::Outside);
    wall != Wall::None || cli == Cli::Claude || cli == Cli::Codex && !claude_only
}

pub(crate) fn open(state: &State, ctx: Ctx<'_>, cli: Cli, model: &str) -> bool {
    quote(state, ctx.now, ctx.claude_account, cli, model, &Reservations::default(), None).open
}

const POLLED_MAX_AGE: i64 = 10 * 60_000;
const UNTOUCHED_SPARE: u32 = 50;
// Two hours at normal weekly pace seed a week's measured burn, so its first readings move the factor little.
const SEED_MS: f64 = 2.0 * 3_600_000.0;

#[derive(Debug, Default, Clone)]
pub struct Reservations(pub BTreeMap<String, (Cli, String, f64)>);

impl Reservations {
    // The points held against a pair's account windows, all its bucket's seats at the account rate, and against
    // Claude Fable's own week, its Fable seats at the Fable rate.
    fn points(&self, cli: Cli, model: &str) -> (f64, f64) {
        let bucket = bucket(cli, model);
        let week = bench::points_per_dollar(cli, bucket);
        let mut total = 0.0;
        let mut fable = 0.0;
        for (vendor, m, amount) in self.0.values() {
            if *vendor == cli && self::bucket(cli, m) == bucket {
                total += amount;
                if m.contains("fable") {
                    fable += amount;
                }
            }
        }
        let special = if cli == Cli::Claude && model.contains("fable") {
            fable * bench::points_per_dollar(cli, "fable")
        } else {
            0.0
        };
        (total * week, special)
    }
}

fn bucket(cli: Cli, model: &str) -> &'static str {
    if cli == Cli::Agy { agy_bucket(model) } else { "account" }
}

pub(crate) fn pool(cli: Cli, model: &str, account: Option<&str>) -> String {
    pool_key(cli, bucket(cli, model), account)
}

/// Quota points a pair burns per API dollar: Claude Fable at its own week's rate.
pub(crate) fn points_per_dollar(cli: Cli, model: &str) -> f64 {
    let bucket = if cli == Cli::Claude && model.contains("fable") { "fable" } else { bucket(cli, model) };
    bench::points_per_dollar(cli, bucket)
}

#[derive(Debug, Clone, Copy)]
pub struct Quote {
    pub spare: u32,
    pub open: bool,
    /// A window it reads is reached and unexpired: a running engine choice on it is chosen again (fac-835).
    pub reached: bool,
    /// Its bounded pace weighed by its stance, or fixed at 0.2 for burn.
    pub factor: f64,
    pub reserved: f64,
    pub stance: Option<Stance>,
}

pub fn quote(
    state: &State,
    now: i64,
    account: Option<&str>,
    cli: Cli,
    model: &str,
    reservations: &Reservations,
    retry: Option<i64>,
) -> Quote {
    let (account_points, fable_points) = reservations.points(cli, model);
    let reserved = account_points.max(fable_points);
    let key = pool(cli, model, account);
    let prediction = resets::predicted(state, &key, now);
    let Gate { mut spare, shut, gap, reached, weeks, .. } =
        gate(&state.limits, now, account, cli, model, prediction, retry);
    let stance = state.stances.get(&key).filter(|h| h.in_force(now)).map(|h| h.stance);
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
    let pace = factor(&weeks, account_points, fable_points);
    let factor = match stance {
        Some(Stance::Burn) => bench::BURN_FACTOR,
        Some(Stance::Save) => pace * 2.0,
        _ => pace,
    };
    Quote { spare, open, reached, factor, reserved, stance }
}

// The most constrained week's pace governs the pool: its burn rate over the rate its quota left after reservations
// allows until the deadline. A week without a usable pace counts as 1.
fn factor(weeks: &[Week], account: f64, fable: f64) -> f64 {
    let factor = |w: &Week| match *w {
        Week::Fresh => 1.0,
        Week::Pace { burn, fable: own } => {
            let quota = (100.0 - f64::from(burn.used) - if own { fable } else { account }) / 100.0;
            if quota <= 0.0 { bench::FACTOR_CEILING } else { burn.rate * burn.time / quota }
        }
    };
    weeks.iter().map(factor).reduce(f64::max).map_or(1.0, |f| f.clamp(bench::FACTOR_FLOOR, bench::FACTOR_CEILING))
}

// A reached window always closes the pool. Burn can open it when the weekly reading is missing.
struct Gate {
    spare: u32,
    shut: bool,
    gap: bool,
    short: u32,
    reached: bool,
    weeks: Vec<Week>,
}

fn gate(
    limits: &BTreeMap<String, Limit>,
    now: i64,
    account: Option<&str>,
    cli: Cli,
    model: &str,
    prediction: Option<i64>,
    retry: Option<i64>,
) -> Gate {
    let bucket = bucket(cli, model);
    let rows = limits
        .values()
        .filter(|l| l.cli == cli && (cli != Cli::Claude || l.account.as_ref().map(|a| a.id.as_str()) == account));
    let old_rejection = |l: &Limit| l.reached && retry.is_some_and(|at| l.seen_ms < at);
    let required = |name| {
        let row = rows.clone().find(|l| l.bucket == bucket && short_name(&l.window) == name)?;
        if old_rejection(row) { Some(Weekly { spare: 0, left: None }) } else { weekly(row, now, prediction) }
    };
    let fable = cli == Cli::Claude && model.contains("fable");
    let mut gate = Gate {
        spare: 100,
        shut: cli == Cli::Claude && account.is_none(),
        gap: false,
        short: 0,
        reached: false,
        weeks: Vec::new(),
    };
    gate.constrain(required("week"), false);
    if fable {
        gate.constrain(required("fable"), true);
    }
    for row in rows.filter(|l| !old_rejection(l)) {
        gate.read(row, now, cli, model, prediction);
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
            Cli::Agy => false,
        };
        if name == LIMIT_WINDOW && row.bucket == bucket {
            self.closes(row.reached && !expired);
        } else if name == "5h" && (row.bucket == bucket || specific) {
            if !expired {
                self.short = self.short.max(row.percent.unwrap_or_default());
                self.shut |= self.short > bench::SHORT_CEILING;
                self.closes(row.reached);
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

// A week's pace, independent of spare: time left before its deadline and burn rate, both per week, and percent used.
#[derive(Clone, Copy)]
struct Burn {
    time: f64,
    rate: f64,
    used: u32,
}

// A weekly window the quota factor reads: its pace, Fable's own week's apart, or fresh.
#[derive(Clone, Copy)]
enum Week {
    Pace { burn: Burn, fable: bool },
    Fresh,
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
    let projection = super::usage::pace_to(row, prediction);
    let elapsed = pace(Some(0), reported, Some(length), now);
    let spare = match (projection, elapsed) {
        (Some((_, end)), Some((gone, _))) => (100_u64.saturating_sub(end) * u64::from(gone) + 50) / 100,
        _ if untouched => u64::from(UNTOUCHED_SPARE),
        _ if prediction.is_some() && !row.expired(now) => 0,
        _ => return None,
    };
    let time = (reset - now) as f64 / length as f64;
    let rate = burn_rate(row.seen_ms, used, reported.filter(|at| *at > now), length);
    Some(Weekly { spare: u32::try_from(spare).ok()?, left: Some(Burn { time, rate, used }) })
}

// Use per week since the provider's start, seeded at normal pace. Normal pace (1) without a running provider window
// that holds the reading.
fn burn_rate(seen: i64, used: u32, reported: Option<i64>, length: i64) -> f64 {
    let Some(gone) = reported.map(|at| seen - (at - length)).filter(|gone| *gone >= 0) else { return 1.0 };
    let seed = SEED_MS / length as f64;
    (f64::from(used) / 100.0 + seed) / (gone as f64 / length as f64 + seed)
}

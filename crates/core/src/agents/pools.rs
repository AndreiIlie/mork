//! Quota headroom and benchmark inputs for the model and effort pairs a seat can run.

use super::usage::pace;
use mork_types::config::{Cli, Effort, PickModel, Seat, Wall, agy_bucket, bench};
use mork_types::usage::{Held, Limit, Stance, length_ms, pool_key, short_name};
use std::collections::BTreeMap;

// An unwalled Claude seat's deny list exists only in Claude Code. Agy relies on its wall.
pub(super) fn walls_kept(seat: &Seat, cli: Cli) -> bool {
    seat.wall != Wall::None || (cli != Cli::Agy && (seat.cli == Cli::Codex || cli == Cli::Claude))
}

/// The stances held on pools, by [`pool_key`].
pub type Stances = BTreeMap<String, Held>;

const POLLED_MAX_AGE: i64 = 10 * 60_000;
const UNTOUCHED_SPARE: u32 = 50;

#[derive(Debug, Default, Clone)]
pub struct Reservations(pub BTreeMap<String, (Cli, String, f64)>);

impl Reservations {
    fn points(&self, cli: Cli, model: &str) -> (f64, f64) {
        let bucket = bucket(cli, model);
        let (week, short) = bench::points_per_dollar(cli, bucket);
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
            fable * bench::points_per_dollar(cli, "fable").0
        } else {
            0.0
        };
        ((total * week).max(special), total * short)
    }
}

fn bucket(cli: Cli, model: &str) -> &'static str {
    if cli == Cli::Agy { agy_bucket(model) } else { "account" }
}

// Fable spends its own Claude sub-cap, dearer per benchmark dollar than the account's pool.
pub(crate) fn cost_scale(cli: Cli, model: &str) -> f64 {
    let fable = cli == Cli::Claude && model.contains("fable");
    bench::cost_scale(cli, if fable { "fable" } else { bucket(cli, model) })
}

#[derive(Debug, Clone, Copy, serde::Serialize)]
pub struct Quote {
    pub spare: u32,
    pub open: bool,
    pub reserved: f64,
    pub reserved_part: f64,
    pub short: f64,
    pub price: f64,
    /// The stance in force on the pool, which shaped this quote (fac-794).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stance: Option<Stance>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct Offer {
    pub cli: Cli,
    pub model: String,
    pub effort: Effort,
    pub index: f64,
    pub scale: f64,
    pub pool: String,
    #[serde(flatten)]
    pub quote: Quote,
}

impl Offer {
    pub(crate) fn choice(&self, phase: mork_types::config::SeatPhase, why: &str) -> mork_types::state::Choice {
        mork_types::state::Choice {
            cli: self.cli,
            model: self.model.clone(),
            effort: self.effort,
            by: "router".into(),
            phase: Some(phase),
            why: Some(why.into()),
        }
    }
}

pub fn offers(
    limits: &BTreeMap<String, Limit>,
    now: i64,
    account: Option<&str>,
    stances: &Stances,
    seat: &Seat,
    allowed: &[PickModel],
    reserved: &Reservations,
) -> Vec<Offer> {
    let mut offers = Vec::new();
    for entry in allowed.iter().filter(|e| walls_kept(seat, e.cli)) {
        let cli = entry.cli;
        let pool = pool_key(cli, bucket(cli, &entry.model), account);
        let quote = quote(limits, now, account, stances, cli, &entry.model, reserved);
        for &effort in &entry.efforts {
            let Some((index, _)) = bench::benchmark(&entry.model, effort) else { continue };
            if cli.takes(&entry.model, effort) {
                offers.push(Offer {
                    cli,
                    model: entry.model.clone(),
                    effort,
                    index,
                    scale: cost_scale(cli, &entry.model),
                    pool: pool.clone(),
                    quote,
                });
            }
        }
    }
    offers
}

pub fn quote(
    limits: &BTreeMap<String, Limit>,
    now: i64,
    account: Option<&str>,
    stances: &Stances,
    cli: Cli,
    model: &str,
    reservations: &Reservations,
) -> Quote {
    let (reserved, hours) = reservations.points(cli, model);
    let Gate { mut week, short, mut measured, shut, gap } = gate(limits, now, account, cli, model, hours);
    let held = stances.get(&pool_key(cli, bucket(cli, model), account)).filter(|h| h.in_force(now));
    let stance = held.map(|h| h.stance);
    let mut open = !shut && !gap;
    match stance {
        Some(Stance::Skip) => open = false,
        Some(Stance::Save) => week = week.stanced(bench::SAVE_SPARE),
        Some(Stance::Burn) => {
            // The stance stands in for a weekly reading that is missing, and for the price's in-flight part.
            week = week.stanced(bench::BURN_SPARE);
            open = !shut;
            measured = true;
        }
        None => {}
    }
    let reserved_part = (reserved / 20.0).min(1.0);
    let price = week.price + if measured { bench::PRICE * (short + reserved_part) } else { 0.0 };
    Quote { spare: week.spare, open, reserved, reserved_part, short, price, stance }
}

// What a model's pool readings say before any stance. `shut` is a window that closes the pool whatever else is read,
// `gap` a required weekly reading that is missing: only a `burn` stance opens past a gap.
struct Gate {
    week: Weekly,
    short: f64,
    measured: bool,
    shut: bool,
    gap: bool,
}

fn gate(limits: &BTreeMap<String, Limit>, now: i64, account: Option<&str>, cli: Cli, model: &str, hours: f64) -> Gate {
    let bucket = bucket(cli, model);
    let rows = limits
        .values()
        .filter(|l| l.cli == cli && (cli != Cli::Claude || l.account.as_ref().map(|a| a.id.as_str()) == account));
    let required = |name| weekly(rows.clone().find(|l| l.bucket == bucket && short_name(&l.window) == name)?, now);
    let fable = cli == Cli::Claude && model.contains("fable");
    let no_spare = Weekly::with_spare(0);
    let main = required("week");
    let mut measured = main.is_some();
    let mut week = main.unwrap_or(no_spare);
    if fable {
        let extra = required("fable");
        measured &= extra.is_some();
        week.constrain(extra.unwrap_or(no_spare));
    }
    let mut gate = Gate { week, short: 0.0, measured, shut: cli == Cli::Claude && account.is_none(), gap: !measured };
    for row in rows {
        gate.read(row, now, hours, cli, model);
    }
    gate
}

impl Gate {
    fn read(&mut self, row: &Limit, now: i64, hours: f64, cli: Cli, model: &str) {
        let bucket = bucket(cli, model);
        let fable = cli == Cli::Claude && model.contains("fable");
        let name = short_name(&row.window);
        let expired = row.expired(now);
        let specific = match cli {
            Cli::Claude => name.strip_prefix("week ").is_some_and(|suffix| model.contains(suffix)),
            Cli::Codex => row.bucket == model,
            Cli::Agy => false,
        };
        if name == "5h" && (row.bucket == bucket || specific) {
            let part = short_part(row, now, hours);
            self.measured |= part.is_some();
            self.short = self.short.max(part.unwrap_or_default());
            self.shut |= !expired && (row.reached || row.percent.is_some_and(|p| p > bench::SHORT_CEILING));
        } else if specific || row.bucket == bucket && (name == "week" || fable && name == "fable") {
            if !expired && row.reached {
                self.shut = true;
                self.week.constrain(Weekly::with_spare(0));
                self.measured = true;
            }
            if specific && name.starts_with("week") && (!expired || cli == Cli::Claude) {
                let window = weekly(row, now);
                self.gap |= window.is_none();
                self.week.constrain(window.unwrap_or(Weekly::with_spare(0)));
            }
        }
    }
}

pub fn weekly_price(spare: u32) -> f64 {
    (bench::PRICE * (1.0 - f64::from(spare) / 100.0)).max(bench::PRICE_FLOOR)
}

fn short_part(row: &Limit, now: i64, hours: f64) -> Option<f64> {
    let reset = row.reset_ms()?;
    let (used, left) = if reset <= now {
        (0.0, 1.0)
    } else {
        if row.cli != Cli::Claude && now.saturating_sub(row.seen_ms) > POLLED_MAX_AGE {
            return None;
        }
        (f64::from(row.percent?), ((reset - now) as f64 / length_ms(&row.window)? as f64).clamp(0.0, 1.0))
    };
    Some((((used + hours) * (1.0 + left) / f64::from(bench::SHORT_CEILING)).min(1.0)).powi(2) * left)
}

#[derive(Clone, Copy)]
struct Weekly {
    spare: u32,
    price: f64,
}

impl Weekly {
    fn with_spare(spare: u32) -> Self {
        Self { spare, price: weekly_price(spare) }
    }

    fn constrain(&mut self, other: Self) {
        self.spare = self.spare.min(other.spare);
        self.price = self.price.max(other.price);
    }

    // A stance replaces the spare the readings gave and the price follows it, but never lowers an ahead-of-pace
    // price: `weekly` makes that one the only price above `PRICE`.
    fn stanced(self, spare: u32) -> Self {
        let ahead = if self.price > bench::PRICE { self.price } else { 0.0 };
        Self { spare, price: weekly_price(spare).max(ahead) }
    }
}

fn weekly(row: &Limit, now: i64) -> Option<Weekly> {
    if row.cli == Cli::Claude && row.expired(now) {
        // The reset lifts the old gate, but only a new reading can show spare in the new week.
        return Some(Weekly::with_spare(0));
    }
    if row.cli != Cli::Claude && now.saturating_sub(row.seen_ms) > POLLED_MAX_AGE {
        return None;
    }
    let Some(reset) = row.reset_ms().filter(|r| *r > now) else {
        return (row.cli != Cli::Claude && !row.reached && row.percent == Some(0))
            .then(|| Weekly::with_spare(UNTOUCHED_SPARE));
    };
    let length = length_ms(&row.window)?;
    let used = row.percent?;
    let (_, end) = pace(Some(used), Some(reset), Some(length), row.seen_ms)?;
    let (gone, _) = pace(Some(0), Some(reset), Some(length), now)?;
    let spare = u32::try_from((100_u64.saturating_sub(end) * u64::from(gone) + 50) / 100).ok()?;
    let quota_left = 100_u32.saturating_sub(used).max(1);
    let ratio = (reset - now) as f64 * 100.0 / (length as f64 * f64::from(quota_left));
    let price = if ratio > 1.0 { bench::PRICE * ratio } else { weekly_price(spare) };
    Some(Weekly { spare, price })
}

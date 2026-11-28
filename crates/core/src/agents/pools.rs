//! Quota headroom and benchmark inputs for the model and effort pairs a seat can run.

use super::usage::pace;
use mork_types::config::{Cli, Effort, PickModel, Seat, Wall, agy_bucket, bench};
use mork_types::usage::{Limit, length_ms, pool_name, short_name};
use std::collections::BTreeMap;

// An unwalled Claude seat's deny list exists only in Claude Code. Agy relies on its wall.
pub(super) fn walls_kept(seat: &Seat, cli: Cli) -> bool {
    seat.wall != Wall::None || (cli != Cli::Agy && (seat.cli == Cli::Codex || cli == Cli::Claude))
}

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
    seat: &Seat,
    allowed: &[PickModel],
    reserved: &Reservations,
) -> Vec<Offer> {
    let mut offers = Vec::new();
    for entry in allowed.iter().filter(|e| walls_kept(seat, e.cli)) {
        let cli = entry.cli;
        let bucket = bucket(cli, &entry.model);
        let pool = pool_name(cli, bucket);
        let pool = if let Some(id) = account.filter(|_| cli == Cli::Claude) { format!("{pool} {id}") } else { pool };
        let quote = quote(limits, now, account, cli, &entry.model, reserved);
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
    cli: Cli,
    model: &str,
    reservations: &Reservations,
) -> Quote {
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
    let mut open = measured && (cli != Cli::Claude || account.is_some());
    let (reserved, hours) = reservations.points(cli, model);
    let mut short = 0.0_f64;
    for row in rows {
        let name = short_name(&row.window);
        let expired = row.expired(now);
        let specific = match cli {
            Cli::Claude => name.strip_prefix("week ").is_some_and(|suffix| model.contains(suffix)),
            Cli::Codex => row.bucket == model,
            Cli::Agy => false,
        };
        if name == "5h" && (row.bucket == bucket || specific) {
            let part = short_part(row, now, hours);
            measured |= part.is_some();
            short = short.max(part.unwrap_or_default());
            if !expired {
                open &= !row.reached && row.percent.is_none_or(|p| p <= bench::SHORT_CEILING);
            }
        } else if specific || row.bucket == bucket && (name == "week" || fable && name == "fable") {
            if !expired && row.reached {
                open = false;
                week.constrain(no_spare);
                measured = true;
            }
            if specific && name.starts_with("week") && (!expired || cli == Cli::Claude) {
                let window = weekly(row, now);
                open &= window.is_some();
                week.constrain(window.unwrap_or(no_spare));
            }
        }
    }
    let reserved_part = (reserved / 20.0).min(1.0);
    let price = week.price + if measured { bench::PRICE * (short + reserved_part) } else { 0.0 };
    Quote { spare: week.spare, open, reserved, reserved_part, short, price }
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

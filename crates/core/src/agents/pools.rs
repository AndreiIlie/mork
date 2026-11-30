//! Quota headroom for the pools a seat can use.

use super::usage::pace;
use mork_types::config::{Cli, Seat, Wall, agy_bucket, bench};
use mork_types::usage::{Held, Limit, Stance, length_ms, pool_key, short_name};
use std::collections::BTreeMap;

// An unwalled Claude seat's deny list exists only in Claude Code. Agy relies on its wall.
pub(crate) fn walls_kept(seat: &Seat, cli: Cli) -> bool {
    seat.wall != Wall::None || (cli != Cli::Agy && (seat.cli == Cli::Codex || cli == Cli::Claude))
}

/// The stances held on pools, by [`pool_key`].
pub type Stances = BTreeMap<String, Held>;

const POLLED_MAX_AGE: i64 = 10 * 60_000;
const UNTOUCHED_SPARE: u32 = 50;

#[derive(Debug, Default, Clone)]
pub struct Reservations(pub BTreeMap<String, (Cli, String, f64)>);

impl Reservations {
    fn points(&self, cli: Cli, model: &str) -> f64 {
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
        (total * week).max(special)
    }
}

fn bucket(cli: Cli, model: &str) -> &'static str {
    if cli == Cli::Agy { agy_bucket(model) } else { "account" }
}

pub(crate) fn pool(cli: Cli, model: &str, account: Option<&str>) -> String {
    pool_key(cli, bucket(cli, model), account)
}

#[derive(Debug, Clone, Copy)]
pub struct Quote {
    pub spare: u32,
    pub open: bool,
    pub reserved: f64,
    pub stance: Option<Stance>,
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
    let reserved = reservations.points(cli, model);
    let Gate { mut spare, shut, gap } = gate(limits, now, account, cli, model);
    let stance = stances.get(&pool(cli, model, account)).filter(|h| h.in_force(now)).map(|h| h.stance);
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
    Quote { spare, open, reserved, stance }
}

// A reached window always closes the pool. Burn can open it when the weekly reading is missing.
struct Gate {
    spare: u32,
    shut: bool,
    gap: bool,
}

fn gate(limits: &BTreeMap<String, Limit>, now: i64, account: Option<&str>, cli: Cli, model: &str) -> Gate {
    let bucket = bucket(cli, model);
    let rows = limits
        .values()
        .filter(|l| l.cli == cli && (cli != Cli::Claude || l.account.as_ref().map(|a| a.id.as_str()) == account));
    let required = |name| weekly(rows.clone().find(|l| l.bucket == bucket && short_name(&l.window) == name)?, now);
    let fable = cli == Cli::Claude && model.contains("fable");
    let main = required("week");
    let mut gate =
        Gate { spare: main.unwrap_or(0), shut: cli == Cli::Claude && account.is_none(), gap: main.is_none() };
    if fable {
        gate.constrain(required("fable"));
    }
    for row in rows {
        gate.read(row, now, cli, model);
    }
    gate
}

impl Gate {
    fn constrain(&mut self, spare: Option<u32>) {
        self.gap |= spare.is_none();
        self.spare = self.spare.min(spare.unwrap_or(0));
    }

    fn read(&mut self, row: &Limit, now: i64, cli: Cli, model: &str) {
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
            self.shut |= !expired && (row.reached || row.percent.is_some_and(|p| p > bench::SHORT_CEILING));
        } else if specific || row.bucket == bucket && (name == "week" || fable && name == "fable") {
            if !expired && row.reached {
                self.shut = true;
                self.spare = 0;
            }
            if specific && name.starts_with("week") && (!expired || cli == Cli::Claude) {
                self.constrain(weekly(row, now));
            }
        }
    }
}

fn weekly(row: &Limit, now: i64) -> Option<u32> {
    if row.cli == Cli::Claude && row.expired(now) {
        // The reset lifts the old gate, but only a new reading can show spare in the new week.
        return Some(0);
    }
    if row.cli != Cli::Claude && now.saturating_sub(row.seen_ms) > POLLED_MAX_AGE {
        return None;
    }
    let Some(reset) = row.reset_ms().filter(|r| *r > now) else {
        return (row.cli != Cli::Claude && !row.reached && row.percent == Some(0)).then_some(UNTOUCHED_SPARE);
    };
    let length = length_ms(&row.window)?;
    let used = row.percent?;
    let (_, end) = pace(Some(used), Some(reset), Some(length), row.seen_ms)?;
    let (gone, _) = pace(Some(0), Some(reset), Some(length), now)?;
    u32::try_from((100_u64.saturating_sub(end) * u64::from(gone) + 50) / 100).ok()
}

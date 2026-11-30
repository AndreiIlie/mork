//! Quota headroom for the pools a seat can use.

use super::usage::pace;
use crate::decide::Ctx;
use crate::state::State;
use mork_types::config::{Cli, Effort, ReviewKind, Wall, agy_bucket, bench};
use mork_types::state::Agent;
use mork_types::usage::{Held, LIMIT_WINDOW, Limit, Stance, length_ms, pool_key, short_name};
use mork_types::view::{Availability, MenuPair, ModelChoice};
use std::collections::BTreeMap;

// An unwalled Claude seat's deny list exists only in Claude Code. Agy relies on its wall.
pub(crate) fn walls_kept(wall: Wall, seat: &str, review: Option<ReviewKind>, cli: Cli) -> bool {
    let claude_only = matches!(seat, "foreman" | "echo")
        || matches!(seat, "reviewer" | "review-foreman") && review != Some(ReviewKind::Outside);
    wall != Wall::None || cli == Cli::Claude || cli == Cli::Codex && !claude_only
}

pub(crate) fn open(state: &State, ctx: Ctx<'_>, cli: Cli, model: &str) -> bool {
    quote(&state.limits, ctx.now, ctx.claude_account, &state.stances, cli, model, &Reservations::default()).open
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
    /// Its pace, the share of the week left over the share of the quota left, bounded, then weighed by its stance.
    pub factor: f64,
    pub reserved: f64,
    pub stance: Option<Stance>,
    pub tag: Availability,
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
    let Gate { mut spare, shut, gap, balance, short, reached, weeks } = gate(limits, now, account, cli, model);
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
    let balance = balance.map(|left| left - reserved);
    let tag = match stance {
        Some(Stance::Burn) => Availability::Plentiful,
        Some(Stance::Save) => Availability::Scarce,
        _ if short > 70 || balance.is_some_and(|left| left < 0.0) => Availability::Scarce,
        _ if balance.is_some_and(|left| left >= 20.0) => Availability::Plentiful,
        _ => Availability::Normal,
    };
    let pace = factor(&weeks, reserved);
    let factor = match stance {
        Some(Stance::Burn) => pace / 2.0,
        Some(Stance::Save) => pace * 2.0,
        _ => pace,
    };
    Quote { spare, open, reached, factor, reserved, stance, tag }
}

// The largest window's share of the week left over its share of the quota left, reservations spent; 1 with none read.
fn factor(weeks: &[Left], reserved: f64) -> f64 {
    let factor = |w: &Left| {
        let quota = (100.0 - f64::from(w.used) - reserved) / 100.0;
        if quota <= 0.0 { bench::FACTOR_CEILING } else { w.time / quota }
    };
    weeks.iter().map(factor).reduce(f64::max).map_or(1.0, |f| f.clamp(bench::FACTOR_FLOOR, bench::FACTOR_CEILING))
}

// A reached window always closes the pool. Burn can open it when the weekly reading is missing.
struct Gate {
    spare: u32,
    shut: bool,
    gap: bool,
    balance: Option<f64>,
    short: u32,
    reached: bool,
    weeks: Vec<Left>,
}

fn gate(limits: &BTreeMap<String, Limit>, now: i64, account: Option<&str>, cli: Cli, model: &str) -> Gate {
    let bucket = bucket(cli, model);
    let rows = limits
        .values()
        .filter(|l| l.cli == cli && (cli != Cli::Claude || l.account.as_ref().map(|a| a.id.as_str()) == account));
    let required = |name| weekly(rows.clone().find(|l| l.bucket == bucket && short_name(&l.window) == name)?, now);
    let fable = cli == Cli::Claude && model.contains("fable");
    let mut gate = Gate {
        spare: 100,
        shut: cli == Cli::Claude && account.is_none(),
        gap: false,
        balance: None,
        short: 0,
        reached: false,
        weeks: Vec::new(),
    };
    gate.constrain(required("week"));
    if fable {
        gate.constrain(required("fable"));
    }
    for row in rows {
        gate.read(row, now, cli, model);
    }
    gate
}

impl Gate {
    fn constrain(&mut self, week: Option<Weekly>) {
        self.gap |= week.is_none();
        self.spare = self.spare.min(week.as_ref().map_or(0, |w| w.spare));
        self.weeks.extend(week.as_ref().and_then(|w| w.left));
        if let Some(balance) = week.and_then(|w| w.balance) {
            self.balance = Some(self.balance.map_or(balance, |left| left.min(balance)));
        }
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
                self.constrain(weekly(row, now));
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
    balance: Option<f64>,
    left: Option<Left>,
}

// A weekly window's share of the week left, 0 to 1, and its whole percent used.
#[derive(Clone, Copy)]
struct Left {
    time: f64,
    used: u32,
}

fn weekly(row: &Limit, now: i64) -> Option<Weekly> {
    if row.cli == Cli::Claude && row.expired(now) {
        // The reset lifts the old gate, but only a new reading can show spare in the new week.
        return Some(Weekly { spare: 0, balance: None, left: None });
    }
    if row.cli != Cli::Claude && now.saturating_sub(row.seen_ms) > POLLED_MAX_AGE {
        return None;
    }
    let Some(reset) = row.reset_ms().filter(|r| *r > now) else {
        return (row.cli != Cli::Claude && !row.reached && row.percent == Some(0)).then_some(Weekly {
            spare: UNTOUCHED_SPARE,
            balance: None,
            left: None,
        });
    };
    let length = length_ms(&row.window)?;
    let used = row.percent?;
    let (_, end) = pace(Some(used), Some(reset), Some(length), row.seen_ms)?;
    let (gone, _) = pace(Some(0), Some(reset), Some(length), now)?;
    let spare = u32::try_from((100_u64.saturating_sub(end) * u64::from(gone) + 50) / 100).ok()?;
    let time = (reset - now) as f64 / length as f64;
    let balance = Some(100.0 - f64::from(used) - time * 100.0);
    Some(Weekly { spare, balance, left: Some(Left { time, used }) })
}

/// The open pairs a foreman seat can start on.
pub fn foreman_menu(state: &State, seat: &str, ctx: Ctx<'_>) -> Vec<MenuPair> {
    menu_pairs(foreman_models(state, seat, ctx))
}

pub(crate) struct OpenModel {
    model: ModelChoice,
    efforts: Vec<Effort>,
    pub(crate) pool: String,
    pub(crate) quote: Quote,
}

pub(crate) fn foreman_models(state: &State, seat: &str, ctx: Ctx<'_>) -> Vec<OpenModel> {
    let review = seat == "review-foreman";
    let a = super::foremen::foreman(&mork_types::CardId::new("menu"), review);
    let at = review.then_some(ReviewKind::Inside);
    let reserved = crate::routing::reservations::snapshot(state, ctx);
    open_models(state, ctx, &a, at, &reserved)
}

pub(super) fn menu(
    state: &State,
    ctx: Ctx<'_>,
    a: &Agent,
    at: Option<ReviewKind>,
    reserved: &Reservations,
) -> Vec<MenuPair> {
    menu_pairs(open_models(state, ctx, a, at, reserved))
}

fn open_models(
    state: &State,
    ctx: Ctx<'_>,
    a: &Agent,
    at: Option<ReviewKind>,
    reserved: &Reservations,
) -> Vec<OpenModel> {
    super::models::permissions(ctx.config, a, at)
        .into_iter()
        .filter_map(|(model, efforts)| {
            let quote =
                quote(&state.limits, ctx.now, ctx.claude_account, &state.stances, model.cli, &model.model, reserved);
            let pool = pool(model.cli, &model.model, ctx.claude_account);
            quote.open.then_some(OpenModel { model, efforts, pool, quote })
        })
        .collect()
}

fn menu_pairs(models: Vec<OpenModel>) -> Vec<MenuPair> {
    models
        .into_iter()
        .flat_map(|OpenModel { model, efforts, pool, quote }| {
            efforts.into_iter().map(move |effort| MenuPair {
                cli: model.cli,
                model: model.model.clone(),
                label: model.label.clone(),
                effort,
                pool: pool.clone(),
                tag: quote.tag,
            })
        })
        .collect()
}

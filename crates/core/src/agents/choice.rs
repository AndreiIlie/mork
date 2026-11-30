//! The engine's choice of a seat's model and effort (fac-835): each open, priced pair scored for the seat's deciding
//! topic scores its Elo less demand times its price times its pool's quota factor, and the highest runs.

use std::collections::{BTreeMap, BTreeSet};

use mork_types::CardId;
use mork_types::card::Mode;
use mork_types::choice::{Deciding, Difficulty, Key, Row, Topic};
use mork_types::state::{Agent, AgentStatus, Choice};
use serde_json::{Value, json};

use super::pools::{self, Reservations, walls_kept};
use crate::decide::Ctx;
use crate::messages::places;
use crate::post::Poster;
use crate::state::State;

/// The `by` of a choice the engine made: only such a choice is ever made again.
pub const ENGINE: &str = "engine";

/// Why the engine chose.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// The seat had no pair yet.
    Start,
    /// Its engine choice's pool closed under it.
    PoolClosed,
}

impl Why {
    fn as_str(self) -> &'static str {
        match self {
            Self::Start => "start",
            Self::PoolClosed => "pool closed",
        }
    }
}

/// The pair chosen, and its `seat.choice` record.
pub struct Chosen {
    pub choice: Choice,
    pub record: Value,
}

struct Candidate<'a> {
    key: &'a Key,
    row: &'a Row,
    price: f64,
    factor: f64,
    score: f64,
}

#[derive(Default)]
struct Field<'a> {
    scored: usize,
    unpriced: BTreeSet<String>,
    open: Vec<Candidate<'a>>,
}

/// The maker of a model, by its id on any CLI.
pub fn maker(model: &str) -> Option<&'static str> {
    [("claude-", "anthropic"), ("gpt-", "openai"), ("gemini-", "google")]
        .into_iter()
        .find(|(prefix, _)| model.starts_with(prefix))
        .map(|(_, m)| m)
}

/// The highest-scoring open, priced pair scored for `a` at its rating, leaving out the pool `without`; else why none.
pub fn choose(state: &State, ctx: Ctx<'_>, a: &Agent, why: Why, without: Option<&str>) -> Result<Chosen, String> {
    choose_at(state, ctx, a, why, without, places::card_of(state, &a.place).and_then(|id| state.cards.get(&id)))
}

fn choose_at(
    state: &State,
    ctx: Ctx<'_>,
    a: &Agent,
    why: Why,
    without: Option<&str>,
    card: Option<&mork_types::card::Card>,
) -> Result<Chosen, String> {
    let unrated = || format!("`{}` has no difficulty to choose by", a.key);
    let difficulty = a.difficulty.as_ref().ok_or_else(unrated)?;
    let d = difficulty.deciding(a.seat.as_str(), ctx.scores).ok_or_else(unrated)?;
    let demand = ctx.scores.demand(a.seat.as_str(), d.topic, d.capped);
    let mut field = field(state, ctx, a, &d, demand, without, card);
    field.open.sort_by_key(|c| c.row.index);
    // Rows in file order: a later row wins only by a strictly higher score.
    let best = field.open.iter().fold(None::<&Candidate<'_>>, |best, c| match best {
        Some(b) if b.score >= c.score => Some(b),
        _ => Some(c),
    });
    let Some(best) = best else { return Err(none_open(a, &d, field.scored, &field.unpriced)) };
    let choice =
        Choice { cli: best.key.cli, model: best.key.model.clone(), effort: best.key.effort, by: ENGINE.into() };
    let record = record(a, difficulty, &d, demand, &field.open, &choice, why);
    Ok(Chosen { choice, record })
}

fn field<'a>(
    state: &State,
    ctx: Ctx<'a>,
    a: &Agent,
    d: &Deciding,
    demand: f64,
    without: Option<&str>,
    card: Option<&mork_types::card::Card>,
) -> Field<'a> {
    let seat = a.seat.as_str();
    let wall = ctx.config.seat_wall(seat);
    let at = card.and_then(|c| super::models::standing_on(state, c));
    let reserved = crate::routing::reservations::snapshot(state, ctx);
    let makers = makers(state, a, card);
    let mut field = Field::default();
    for (key, row) in ctx.scores.rows(seat, d.topic) {
        if !key.cli.takes(&key.model, key.effort) || !walls_kept(wall, seat, at, key.cli) {
            continue;
        }
        field.scored += 1;
        let pool = pools::pool(key.cli, &key.model, ctx.claude_account);
        let Some(monthly) = ctx.config.pool_prices.get(&pool) else {
            field.unpriced.insert(pool);
            continue;
        };
        let (limits, account, stances) = (&state.limits, ctx.claude_account, &state.stances);
        let quote = pools::quote(limits, ctx.now, account, stances, key.cli, &key.model, &reserved);
        if !quote.open || without == Some(pool.as_str()) {
            continue;
        }
        // The operator's dollars: API dollars as quota points, a point a hundredth of the pool's week.
        let point = f64::from(*monthly) * 12.0 / 52.0 / 100.0;
        let price = row.price * pools::points_per_dollar(key.cli, &key.model) * point;
        let same = maker(&key.model).and_then(|m| makers.get(m)).copied().unwrap_or(0);
        let factor = quote.factor * (1.0 + 0.1 * f64::from(same));
        field.open.push(Candidate { key, row, price, factor, score: row.elo - demand * price * factor });
    }
    field
}

// The live seats of its card and its linked review card, counted by their model's maker: itself and foreman DMs,
// which share their room's seat, left out.
fn makers(state: &State, a: &Agent, card: Option<&mork_types::card::Card>) -> BTreeMap<&'static str, u32> {
    let cards = linked(card);
    let mut out = BTreeMap::new();
    for o in state.agents.values() {
        let other = o.key != a.key && o.retiring.is_none() && !o.key.as_str().ends_with("/dm");
        if !other
            || !places::card_of(state, &o.place)
                .is_some_and(|c| cards.contains(&c) && state.cards.get(&c).is_some_and(|c| c.stage.is_live()))
        {
            continue;
        }
        if let Some(m) = o.pending.as_ref().or(o.choice.as_ref()).and_then(|c| maker(&c.model)) {
            *out.entry(m).or_insert(0) += 1;
        }
    }
    out
}

fn linked(card: Option<&mork_types::card::Card>) -> Vec<CardId> {
    let Some(c) = card else { return Vec::new() };
    let other = match c.mode {
        Mode::Full => Some(crate::reviews::gate::id_of(c)),
        Mode::Review => crate::reviews::gate::subject_of(c).cloned(),
        Mode::Light | Mode::Report => None,
    };
    std::iter::once(c.id.clone()).chain(other).collect()
}

fn none_open(a: &Agent, d: &Deciding, scored: usize, unpriced: &BTreeSet<String>) -> String {
    let at = d.topic.map_or_else(|| d.capped.to_string(), |t| format!("{} {}", t.as_str(), d.capped));
    let why = if scored == 0 {
        "no model and effort has a score for it".to_owned()
    } else {
        format!("none of its {scored} scored pairs is on an open, priced pool")
    };
    let names: Vec<&str> = unpriced.iter().map(String::as_str).collect();
    let unpriced =
        if names.is_empty() { String::new() } else { format!("; [pool_prices] has no price for {}", names.join(", ")) };
    format!("the engine can't choose a model and effort for `{}` at {at}: {why}{unpriced}", a.key)
}

fn record(
    a: &Agent,
    difficulty: &Difficulty,
    d: &Deciding,
    demand: f64,
    open: &[Candidate<'_>],
    chosen: &Choice,
    why: Why,
) -> Value {
    let round = |x: f64, places: i32| (x * 10f64.powi(places)).round() / 10f64.powi(places);
    let candidates: Vec<Value> = open
        .iter()
        .map(|c| {
            json!({"cli": c.key.cli.as_str(), "model": c.key.model, "effort": c.key.effort.as_str(), "elo": c.row.elo,
                   "price": round(c.price, 4), "factor": round(c.factor, 3), "score": round(c.score, 1)})
        })
        .collect();
    json!({"agent": a.key.as_str(), "why": why.as_str(), "ratings": difficulty.to_string(),
           "topic": d.topic.map(Topic::as_str), "given": d.given, "capped": d.capped, "demand": round(demand, 1),
           "candidates": candidates,
           "chosen": {"cli": chosen.cli.as_str(), "model": chosen.model, "effort": chosen.effort.as_str()}})
}

/// Chooses for `a` and queues the pair for its next turn, journaling `seat.choice` on its card.
pub fn assign(p: &mut Poster<'_>, a: &mut Agent, why: Why, without: Option<&str>, ctx: Ctx<'_>) -> Result<(), String> {
    let card = a.key.as_str().split_once('/').map(|(card, _)| CardId::new(card)).and_then(|id| p.card(&id));
    let Chosen { choice, record } = choose_at(p.state, ctx, a, why, without, card.as_ref())?;
    super::models::apply_pick(a, choice);
    p.journal("seat.choice", card.as_ref().map(|c| c.id.as_str()), record);
    Ok(())
}

/// Whether a rated seat waits on the engine: no pair yet, or its engine choice's pool closed under it. An unlaunched
/// choice needs an open pool; one its session launched moves only for a reached window.
pub fn held(state: &State, a: &Agent, ctx: Ctx<'_>) -> bool {
    if a.difficulty.is_none() || super::closing::ending_turn(a) {
        return false;
    }
    let Some(c) = a.pending.as_ref().or(a.choice.as_ref()) else { return true };
    if c.by != ENGINE {
        return false;
    }
    let (limits, account, stances) = (&state.limits, ctx.claude_account, &state.stances);
    let quote = pools::quote(limits, ctx.now, account, stances, c.cli, &c.model, &Reservations::default());
    if a.pending.is_some() || !a.session_started {
        let pool = pools::pool(c.cli, &c.model, account);
        !quote.open
            || !ctx.config.pool_prices.contains_key(&pool)
            || !c.cli.takes(&c.model, c.effort)
            || !walls_kept(ctx.config.seat_wall(&a.seat), &a.seat, super::models::standing(state, a), c.cli)
            || !a.difficulty.as_ref().and_then(|d| d.deciding(&a.seat, ctx.scores)).is_some_and(|d| {
                ctx.scores
                    .rows(&a.seat, d.topic)
                    .any(|(key, _)| (key.cli, &key.model, key.effort) == (c.cli, &c.model, c.effort))
            })
    } else {
        quote.reached
    }
}

/// Each held seat owed a turn is chosen again at its rating, a limit's wait included; with none open it keeps waiting,
/// asking nobody.
pub(crate) fn rechoose(p: &mut Poster<'_>, ctx: Ctx<'_>) {
    let waiting = p.agents_where(|a| may_wait(a, ctx.now) && held(p.state, a, ctx));
    for mut a in waiting {
        let why = if a.pending.is_some() || a.choice.is_some() { Why::PoolClosed } else { Why::Start };
        if assign(p, &mut a, why, None, ctx).is_ok() {
            if matches!(a.status, AgentStatus::Waiting { .. }) {
                a.status = AgentStatus::Idle;
            }
            a.not_before = None;
            p.put_agent(a);
        }
    }
}

// Owed a turn that nothing of its own holds but its pool: a limit's wait, which an open candidate ends, included.
fn may_wait(a: &Agent, now: i64) -> bool {
    let free = match a.status {
        AgentStatus::Waiting { .. } => true,
        AgentStatus::Working { .. } | AgentStatus::Cut => false,
        AgentStatus::Idle | AgentStatus::Error { .. } | AgentStatus::Stopped => a.not_before.is_none_or(|t| t <= now),
    };
    a.owed.is_some() && !a.paused && a.retiring.is_none() && free
}

/// A turn that hit its limit: an engine choice is made again at once, leaving out the pool it hit.
pub(crate) fn after_limit(p: &mut Poster<'_>, a: &mut Agent, ctx: Ctx<'_>) -> bool {
    if a.pending.as_ref().is_some_and(|c| c.by != ENGINE) {
        return false;
    }
    let Some(c) = a.choice.as_ref().filter(|c| c.by == ENGINE && a.difficulty.is_some()) else { return false };
    let hit = pools::pool(c.cli, &c.model, ctx.claude_account);
    assign(p, a, Why::PoolClosed, Some(&hit), ctx).is_ok()
}

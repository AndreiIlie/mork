//! The engine's choice of a seat's model and effort (fac-835): each open, priced pair scored for the seat's deciding
//! topic loses its reviewer's same-maker penalty and demand times weekly points times quota factor.

use std::collections::{BTreeMap, BTreeSet};

use mork_types::card::Card;
use mork_types::choice::{Deciding, Difficulty, Key, Row, Topic};
use mork_types::config::{Cli, Config, ReviewKind};
use mork_types::reply::Role;
use mork_types::state::{Agent, AgentStatus, Choice};
use mork_types::{AgentKey, CardId};
use serde_json::{Value, json};

use super::pools::{self, Reservations, walls_kept};
use crate::decide::Ctx;
use crate::post::Poster;
use crate::state::State;

/// The `by` of a choice the engine made: only such a choice is ever made again.
pub const ENGINE: &str = "engine";

// The Elo a reviewer's pair loses when a model of its maker built the reviewed card (fac-860).
const BUILDER_MAKER_PENALTY: f64 = 35.0;
// The Elo it loses for each other live reviewer of its maker on its review card.
const REVIEWER_MAKER_PENALTY: f64 = 15.0;

/// Why the engine chose.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// The seat had no pair yet.
    Start,
    /// Its engine choice's pool closed under it.
    PoolClosed,
    /// A child's provider refused its turn for a content policy (fac-827).
    PolicyRefused,
}

impl Why {
    fn as_str(self) -> &'static str {
        match self {
            Self::Start => "start",
            Self::PoolClosed => "pool closed",
            Self::PolicyRefused => "policy refused",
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
    account: Option<&'a str>,
    pool: String,
    pool_order: usize,
    row: &'a Row,
    price: f64,
    factor: f64,
    penalty: f64,
    score: f64,
}

#[derive(Default)]
struct Field<'a> {
    scored: usize,
    unpriced: BTreeSet<String>,
    vibe_issue: Option<String>,
    open: Vec<Candidate<'a>>,
    wait_for_five_hour: bool,
}

pub(super) struct Unavailable {
    pub(super) message: String,
    pub(super) wait_for_five_hour: bool,
}

/// The maker of a model, by its id on any CLI.
pub fn maker(model: &str) -> Option<&'static str> {
    [("claude-", "anthropic"), ("gpt-", "openai"), ("gemini-", "google"), ("mistral-", "mistral")]
        .into_iter()
        .find(|(prefix, _)| model.starts_with(prefix))
        .map(|(_, m)| m)
}

/// Account options to evaluate for a CLI: every configured Claude subscription in file order, or `[None]`.
pub(crate) fn pool_accounts(config: &Config, cli: Cli) -> Vec<Option<&str>> {
    if cli == Cli::Claude { config.claude_pools().map(|(name, _)| Some(name)).collect() } else { vec![None] }
}

/// The highest-scoring open, priced pair scored for `a` at its rating, leaving out the pool `without`; else why none.
pub fn choose(state: &State, ctx: Ctx<'_>, a: &Agent, why: Why, without: Option<&str>) -> Result<Chosen, String> {
    choose_in(&Poster::for_ctx(state, ctx), ctx, a, why, without).map_err(|e| e.message)
}

// As the decision has its cards and seats so far, so seats chosen in one decision see each other.
fn choose_in(p: &Poster<'_>, ctx: Ctx<'_>, a: &Agent, why: Why, without: Option<&str>) -> Result<Chosen, Unavailable> {
    let unrated =
        || Unavailable { message: format!("`{}` has no difficulty to choose by", a.key), wait_for_five_hour: false };
    let difficulty = a.difficulty.as_ref().ok_or_else(unrated)?;
    let d = difficulty.deciding(a.seat.as_str(), ctx.scores).ok_or_else(unrated)?;
    let demand = ctx.scores.demand(a.seat.as_str(), d.topic, d.capped);
    let field = field(p, ctx, a, &d, demand, without);
    // Of the open candidates, in their order, the highest score: a later one wins only by a strictly higher one.
    let best = field.open.iter().fold(None::<&Candidate<'_>>, |best, c| match best {
        Some(b) if b.score >= c.score => Some(b),
        _ => Some(c),
    });
    let best = best.ok_or_else(|| Unavailable {
        message: none_open(a, &d, field.scored, &field.unpriced, field.vibe_issue.as_deref()),
        wait_for_five_hour: field.wait_for_five_hour,
    })?;
    let choice = Choice {
        cli: best.key.cli,
        account: best.account.map(str::to_owned),
        model: best.key.model.clone(),
        effort: best.key.effort,
        by: ENGINE.into(),
    };
    let record = record(a, difficulty, &d, demand, &field.open, &choice, why);
    Ok(Chosen { choice, record })
}

// A seat's card by its key, as the decision has it: a card started in it included.
fn card_of(p: &Poster<'_>, a: &Agent) -> Option<Card> {
    a.key.as_str().split_once('/').and_then(|(card, _)| p.card(&CardId::new(card)))
}

fn pinned_pool(card: &Card) -> Option<&str> {
    card.lookback.as_ref()?.pool.as_deref()
}

/// Whether a scored pair can run for a seat now.
pub(crate) enum Eligible {
    Barred,
    Unpriced,
    NoVibeRate(String),
    Closed,
    FiveHourClosed,
    Runs { quote: pools::Quote },
}

/// The one rule for a scored pair: the catalog offers its model on its CLI, which takes its effort and the seat's wall
/// keeps, and its pool is priced and open.
// why: shared eligibility check across choice, held, and lookback headroom without a wrapper struct.
#[allow(clippy::too_many_arguments)]
pub(crate) fn eligible(
    state: &State,
    ctx: Ctx<'_>,
    seat: &str,
    at: Option<ReviewKind>,
    key: &Key,
    account: Option<&str>,
    pool: &str,
    reserved: &Reservations,
    retry: Option<i64>,
) -> Eligible {
    let offered = mork_types::config::offered(key.cli, &key.model);
    let walled = walls_kept(ctx.config.seat_wall(seat), seat, at, key.cli);
    if !offered || !key.cli.takes(&key.model, key.effort) || !walled {
        return Eligible::Barred;
    }
    if ctx.config.pool_monthly(pool).is_none() {
        return Eligible::Unpriced;
    }
    if let Err(why) = super::vibe_quota::check_cli(ctx, key.cli) {
        return Eligible::NoVibeRate(why);
    }
    let quote = pools::quote(state, ctx, account, key.cli, &key.model, reserved, retry);
    if quote.closed_only_on_five_hour {
        return Eligible::FiveHourClosed;
    }
    if quote.open { Eligible::Runs { quote } } else { Eligible::Closed }
}

// What the live seats, as the decision has them, hold against their pools.
fn reserved(p: &Poster<'_>, view: &[&Agent], ctx: Ctx<'_>) -> Reservations {
    let on = |o: &Agent| o.key.as_str().split_once('/').and_then(|(card, _)| p.card_ref(card));
    crate::routing::reservations::snapshot_of(p.state, view.iter().copied(), on, ctx)
}

// The scored pairs a seat's choice weighs, the open ones in score-file then pool order.
fn field<'a>(p: &Poster<'_>, ctx: Ctx<'a>, a: &Agent, d: &Deciding, demand: f64, without: Option<&str>) -> Field<'a> {
    let seat = a.seat.as_str();
    let card = card_of(p, a);
    let pin = card.as_ref().and_then(pinned_pool);
    let at = card.as_ref().and_then(|c| super::models::standing_on(p.state, c));
    let view: Vec<&Agent> = p.all_agents().collect();
    let reserved = reserved(p, &view, ctx);
    let penalties = penalties(p, &view, a, card.as_ref(), at, ctx.config);
    let mut field = Field::default();
    for (key, row) in ctx.scores.rows(seat, d.topic) {
        let penalty = penalties.of(&key.model);
        for (pool_order, account) in pool_accounts(ctx.config, key.cli).into_iter().enumerate() {
            let pool = pools::pool(key.cli, &key.model, account);
            if pin.is_some_and(|pin| pin != pool) {
                continue;
            }
            let allowed = without != Some(pool.as_str()) && !a.refused_clis.contains(&key.cli);
            let check = eligible(p.state, ctx, seat, at, key, account, &pool, &reserved, None);
            if !matches!(check, Eligible::Barred) {
                field.scored += 1;
            }
            match check {
                Eligible::Barred | Eligible::Closed => {}
                Eligible::FiveHourClosed => {
                    field.wait_for_five_hour |= pin.is_some() && allowed;
                }
                Eligible::Unpriced => {
                    field.unpriced.insert(pool);
                }
                Eligible::NoVibeRate(why) => {
                    field.vibe_issue = Some(why);
                }
                Eligible::Runs { quote } if allowed => {
                    let Some(rate) = pools::points_per_dollar(ctx, key.cli, account, &key.model) else {
                        continue;
                    };
                    let price = super::vibe_quota::ranking_price(key.cli, row.price, rate);
                    let factor = quote.factor;
                    let score = row.elo - penalty - demand * price * factor;
                    field.open.push(Candidate { key, account, pool, pool_order, row, price, factor, penalty, score });
                }
                Eligible::Runs { .. } => {}
            }
        }
    }
    field.open.sort_by_key(|c| (c.row.index, c.pool_order));
    field
}

// The makers a reviewer's choice penalizes: those its reviewed card's builder ran on, and its review card's other live
// reviewers', counted.
#[derive(Default)]
struct Penalties<'a> {
    builders: BTreeSet<&'a str>,
    reviewers: BTreeMap<&'static str, u32>,
}

impl Penalties<'_> {
    // The Elo a pair of `model` loses: once for a builder of its maker, and again for each such other reviewer.
    fn of(&self, model: &str) -> f64 {
        let Some(m) = maker(model) else { return 0.0 };
        let built = if self.builders.contains(m) { BUILDER_MAKER_PENALTY } else { 0.0 };
        built + REVIEWER_MAKER_PENALTY * f64::from(self.reviewers.get(m).copied().unwrap_or(0))
    }
}

// A reviewer's penalties, as the decision has its seats: none for any other seat, nor a builder's on a colleague's
// card or one no longer live.
fn penalties<'a>(
    p: &Poster<'_>,
    view: &[&'a Agent],
    a: &Agent,
    card: Option<&Card>,
    at: Option<ReviewKind>,
    config: &Config,
) -> Penalties<'a> {
    let Some(rc) = card.filter(|_| a.role == Role::Reviewer) else { return Penalties::default() };
    let live = |id: &&CardId| p.card(id).is_some_and(|c| c.stage.is_live());
    let reviewed = crate::reviews::gate::reviewed_card_id(p.state, rc).filter(live);
    Penalties { builders: builders(view, reviewed), reviewers: reviewers(view, &a.key, &rc.id, at, config) }
}

fn on_card(a: &Agent, card: &CardId) -> bool {
    a.key.as_str().split_once('/').is_some_and(|(c, _)| c == card.as_str())
}

// Every maker the card's live builder ran on, and its current pair's: a pick it has not launched yet is no maker of it.
fn builders<'a>(view: &[&'a Agent], card: Option<&CardId>) -> BTreeSet<&'a str> {
    let Some(card) = card else { return BTreeSet::new() };
    let seat = |o: &&&'a Agent| {
        o.role == Role::Builder && o.retiring.is_none() && !o.key.as_str().ends_with("/dm") && on_card(o, card)
    };
    let makers = |o: &&'a Agent| {
        let now: Option<&'a str> = o.choice.as_ref().or(o.pending.as_ref()).and_then(|c| maker(&c.model));
        o.makers.iter().map(String::as_str).chain(now)
    };
    view.iter().filter(seat).flat_map(makers).collect()
}

// The review card's other live reviewers, counted by the maker of the offered pair each runs next.
fn reviewers(
    view: &[&Agent],
    me: &AgentKey,
    card: &CardId,
    at: Option<ReviewKind>,
    config: &Config,
) -> BTreeMap<&'static str, u32> {
    let mut out = BTreeMap::new();
    for o in view {
        let other = o.role == Role::Reviewer && &o.key != me && o.retiring.is_none() && on_card(o, card);
        if let Some(m) = super::models::next(config, o, at).and_then(|c| maker(&c.model)).filter(|_| other) {
            *out.entry(m).or_insert(0) += 1;
        }
    }
    out
}

fn none_open(a: &Agent, d: &Deciding, scored: usize, unpriced: &BTreeSet<String>, vibe_issue: Option<&str>) -> String {
    let at = d.topic.map_or_else(|| d.capped.to_string(), |t| format!("{} {}", t.as_str(), d.capped));
    let why = if scored == 0 {
        "no model and effort has a score for it".to_owned()
    } else {
        format!("none of its {scored} scored pairs is on an open, priced pool")
    };
    let tail = super::vibe_quota::missing_pool_notes(unpriced, vibe_issue);
    format!("the engine can't choose a model and effort for `{}` at {at}: {why}{tail}", a.key)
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
    let candidates: Vec<Value> = open
        .iter()
        .map(|c| {
            let mut row = json!({"cli": c.key.cli.as_str(), "pool": c.pool, "model": c.key.model,
                "effort": c.key.effort.as_str(), "elo": c.row.elo, "price": c.price, "factor": c.factor,
                "penalty": c.penalty, "score": c.score});
            if let Some(acc) = c.account {
                row["account"] = json!(acc);
            }
            row
        })
        .collect();
    let pool = pools::pool(chosen.cli, &chosen.model, chosen.account.as_deref());
    let mut picked = json!({"cli": chosen.cli.as_str(), "pool": pool, "model": chosen.model,
                            "effort": chosen.effort.as_str()});
    if let Some(acc) = &chosen.account {
        picked["account"] = json!(acc);
    }
    json!({"agent": a.key.as_str(), "why": why.as_str(), "ratings": difficulty.to_string(),
           "topic": d.topic.map(Topic::as_str), "given": d.given, "capped": d.capped, "demand": demand,
           "price_unit": "weekly_quota_points", "candidates": candidates, "chosen": picked})
}

/// Chooses for `a` and queues the pair for its next turn, journaling `seat.choice` on its card.
pub fn assign(p: &mut Poster<'_>, a: &mut Agent, why: Why, without: Option<&str>, ctx: Ctx<'_>) -> Result<(), String> {
    assign_in(p, a, why, without, ctx).map_err(|e| e.message)
}

pub(super) fn assign_in(
    p: &mut Poster<'_>,
    a: &mut Agent,
    why: Why,
    without: Option<&str>,
    ctx: Ctx<'_>,
) -> Result<(), Unavailable> {
    let Chosen { choice, record } = choose_in(p, ctx, a, why, without)?;
    super::models::apply_pick(a, choice);
    let card = card_of(p, a);
    p.journal("seat.choice", card.as_ref().map(|c| c.id.as_str()), record);
    Ok(())
}

/// Whether a rated seat must wait for the engine to choose a usable pair.
pub fn held(state: &State, a: &Agent, ctx: Ctx<'_>) -> bool {
    hold_reason(state, a, ctx).is_some()
}

pub(super) fn hold_reason(state: &State, a: &Agent, ctx: Ctx<'_>) -> Option<Why> {
    if a.difficulty.is_none() || super::closing::ending_turn(a) {
        return None;
    }
    let card = crate::messages::places::card_of(state, &a.place).and_then(|id| state.cards.get(&id));
    let at = card.and_then(|c| super::models::standing_on(state, c));
    let Some(c) = super::models::next(ctx.config, a, at) else {
        return Some(if a.pending.is_some() || a.choice.is_some() { Why::PoolClosed } else { Why::Start });
    };
    if c.by != ENGINE {
        return None;
    }
    if a.refused_clis.contains(&c.cli) {
        return Some(Why::PolicyRefused);
    }
    let retry = super::resets::retry(state, a, ctx, c.cli, c.account.as_deref(), &c.model);
    // An unlaunched pair must still be eligible. A launched pair can keep running through ordinary quota pressure.
    if a.pending.as_ref() == Some(c) || !a.session_started {
        let d = a.difficulty.as_ref().and_then(|d| d.deciding(&a.seat, ctx.scores));
        let mut rows = d.iter().flat_map(|d| ctx.scores.rows(&a.seat, d.topic));
        let key = rows.find(|(k, _)| (k.cli, k.model.as_str(), k.effort) == (c.cli, c.model.as_str(), c.effort));
        let account = c.account.as_deref();
        let pool = pools::pool(c.cli, &c.model, account);
        let runs = |k: &Key| eligible(state, ctx, &a.seat, at, k, account, &pool, &Reservations::default(), retry);
        return (!key.is_some_and(|(k, _)| matches!(runs(k), Eligible::Runs { .. }))).then_some(Why::PoolClosed);
    }
    let q = pools::quote(state, ctx, c.account.as_deref(), c.cli, &c.model, &Reservations::default(), retry);
    let no_vibe = super::vibe_quota::auto_blocked(ctx, c.cli);
    (q.reached || q.auth_blocked || q.pair_blocked || no_vibe || !q.open && card.and_then(pinned_pool).is_some())
        .then_some(Why::PoolClosed)
}

/// Each held seat owed a turn is chosen again at its rating, a limit's wait included; with none open it keeps waiting,
/// asking nobody.
pub(crate) fn rechoose(p: &mut Poster<'_>, ctx: Ctx<'_>) {
    let waiting: Vec<AgentKey> =
        p.all_agents().filter(|a| may_wait(a, ctx.now) && held(p.state, a, ctx)).map(|a| a.key.clone()).collect();
    for key in waiting {
        // An earlier choice in this tick may have given it a pair: a foreman's DM takes its room's.
        let Some(mut a) = p.agent(&key) else { continue };
        let Some(why) = hold_reason(p.state, &a, ctx) else { continue };
        if let Some(room) = key.as_str().strip_suffix("/dm") {
            if follow_room(p, &mut a, &AgentKey::new(room), None, ctx) {
                super::seats::end_wait(&mut a);
                p.put_agent(a);
            }
            continue;
        }
        if assign(p, &mut a, why, None, ctx).is_ok() {
            super::seats::end_wait(&mut a);
            super::foremen::put_picked(p, a);
        }
    }
}

// A foreman's DM never chooses for itself: it takes its room's pair and rating. On that same pair, closed under it, it
// moves the room, mid-turn or not, only when the room's own rule would; else both hold.
fn follow_room(p: &mut Poster<'_>, dm: &mut Agent, room: &AgentKey, reported: Option<&str>, ctx: Ctx<'_>) -> bool {
    let Some(mut room) = p.agent(room) else { return false };
    let Some(mut pair) = super::foremen::rooms_pair(p, &room) else { return false };
    let same = |c: &Choice| {
        (c.cli, c.account.as_deref(), &c.model, c.effort)
            == (pair.cli, pair.account.as_deref(), &pair.model, pair.effort)
    };
    let at = card_of(p, dm).and_then(|c| super::models::standing_on(p.state, &c));
    if super::models::next(ctx.config, dm, at).is_some_and(same) {
        let hit = pools::pool(pair.cli, &pair.model, pair.account.as_deref());
        if !room_moves(p.state, &room, &pair, reported == Some(hit.as_str()), ctx) {
            return false;
        }
        let quote =
            pools::quote(p.state, ctx, pair.account.as_deref(), pair.cli, &pair.model, &Reservations::default(), None);
        let without = (reported == Some(hit.as_str()) || !quote.pair_blocked).then_some(hit.as_str());
        // A working room keeps its turn's pair and runs the new one, queued, from its next turn.
        if assign(p, &mut room, Why::PoolClosed, without, ctx).is_err() {
            return false;
        }
        if matches!(room.status, AgentStatus::Waiting { .. }) {
            super::seats::end_wait(&mut room);
        }
        let Some(next) = super::foremen::rooms_pair(p, &room) else { return false };
        pair = next;
        p.put_agent(room.clone());
    }
    super::models::apply_pick(dm, pair);
    dm.difficulty = room.difficulty;
    true
}

// The DM follows the room's routing holds and can report a reached limit or expired login on their shared pair.
fn room_moves(state: &State, room: &Agent, pair: &Choice, reported: bool, ctx: Ctx<'_>) -> bool {
    let rated = pair.by == ENGINE && room.difficulty.is_some();
    room.retiring.is_none() && (held(state, room, ctx) || rated && reported)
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

/// A turn that hit its limit or expired auth: an engine choice is made again at once, leaving out that pool.
pub(crate) fn after_limit(p: &mut Poster<'_>, a: &mut Agent, ctx: Ctx<'_>, reported: bool) -> bool {
    if a.pending.as_ref().is_some_and(|c| c.by != ENGINE) {
        return false;
    }
    let Some(c) = a.choice.as_ref().filter(|c| c.by == ENGINE && a.difficulty.is_some()) else { return false };
    let q = pools::quote(p.state, ctx, c.account.as_deref(), c.cli, &c.model, &Reservations::default(), None);
    if !reported && !q.reached && !q.auth_blocked {
        return false;
    }
    let hit = pools::pool(c.cli, &c.model, c.account.as_deref());
    if let Some(room) = a.key.as_str().strip_suffix("/dm") {
        return follow_room(p, a, &AgentKey::new(room), reported.then_some(hit.as_str()), ctx);
    }
    assign(p, a, Why::PoolClosed, Some(&hit), ctx).is_ok()
}

/// Excludes the refusing CLI from the seat's engine choices and tries to choose again. `Err` explains the wait or pick.
pub(crate) fn after_refusal(p: &mut Poster<'_>, a: &mut Agent, cli: Cli, ctx: Ctx<'_>) -> Result<(), String> {
    a.refused_clis.insert(cli);
    let at = super::models::standing(p.state, a);
    if let Some(c) = super::models::next(ctx.config, a, at).filter(|c| c.by != ENGINE) {
        let who = if c.by == "operator" { "the operator's".into() } else { format!("{}'s", c.by) };
        return Err(format!("Its pair stays: it is {who} pick."));
    }
    assign(p, a, Why::PolicyRefused, None, ctx).map_err(|_| "No other CLI is open.".into())
}

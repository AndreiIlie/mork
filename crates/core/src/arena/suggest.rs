//! The Arena's suggestion (fac-836): two pairs the engine's builder choice picks at two ratings of one step; fewest
//! matches first, then the closest Elo, on the newest task at that step they haven't replayed.

use mork_types::arena::{Match, Pair, SEAT, Task};
use mork_types::choice::{Key, Rating, Row, Topic, topics};

use crate::agents::choice::{Eligible, eligible, reserved, scored};
use crate::agents::pools::{Quote, Reservations};
use crate::decide::Ctx;
use crate::post::Poster;
use crate::state::State;

/// A suggested match: its task and its two pairs, not yet drawn to sides.
#[derive(Debug, Clone, PartialEq)]
pub struct Suggestion {
    pub task: Task,
    pub pairs: [Pair; 2],
}

// Two pairs the engine picks at two ratings of one step, with what ranks them.
struct Flip<'a> {
    topic: Topic,
    step: u8,
    pairs: [&'a Key; 2],
    fewest: u32,
    gap: f64,
}

// A pair the builder's choice could run now: its key, its row, its pool's monthly price and its quote.
type Open<'a> = (&'a Key, &'a Row, u32, Quote);

/// The suggestion over every builder topic's replayable tasks, or none when no unreplayed task sits at a flip.
pub fn suggest(state: &State, ctx: Ctx<'_>, tasks: &[Task]) -> Option<Suggestion> {
    let p = Poster::for_ctx(state, ctx);
    let view: Vec<_> = p.all_agents().collect();
    let reserved = reserved(&p, &view, ctx);
    let mut best: Option<(Flip<'_>, &Task)> = None;
    for &topic in topics(SEAT) {
        for flip in flips(state, ctx, topic, &reserved) {
            let Some(task) = newest(state, tasks, &flip) else { continue };
            // Fewest matches of the less-matched pair, then the closest Elo; an earlier one keeps a tie.
            let before = |b: &Flip<'_>| (flip.fewest, flip.gap) < (b.fewest, b.gap);
            if best.as_ref().is_none_or(|(b, _)| before(b)) {
                best = Some((flip, task));
            }
        }
    }
    best.map(|(f, task)| Suggestion { task: task.clone(), pairs: f.pairs.map(pair_of) })
}

// Every two pairs the engine picks within one step of `topic`, each step's picks in the order its ratings reach them.
fn flips<'a>(state: &State, ctx: Ctx<'a>, topic: Topic, reserved: &Reservations) -> Vec<Flip<'a>> {
    let mut open: Vec<Open<'a>> = ctx
        .scores
        .rows(SEAT, Some(topic))
        .filter_map(|(key, row)| match eligible(state, ctx, SEAT, None, key, reserved) {
            Eligible::Runs { monthly, quote, .. } => Some((key, row, monthly, quote)),
            Eligible::Barred | Eligible::Unpriced(_) | Eligible::Closed => None,
        })
        .collect();
    open.sort_by_key(|(_, row, ..)| row.index);
    let mut out = Vec::new();
    for step in 1..=5u8 {
        let mut picks: Vec<(&Key, &Row)> = Vec::new();
        for r in (0..10).filter_map(|tenth| Rating::of_tenths(step * 10 + tenth)) {
            if let Some(pick) = pick(ctx, topic, r, &open).filter(|p| !picks.iter().any(|(k, _)| *k == p.0)) {
                picks.push(pick);
            }
        }
        for (i, (x, xr)) in picks.iter().enumerate() {
            for (y, yr) in &picks[i + 1..] {
                let (fewest, gap) = (xr.matches.min(yr.matches), (xr.elo - yr.elo).abs());
                out.push(Flip { topic, step, pairs: [x, y], fewest, gap });
            }
        }
    }
    out
}

// The engine's pick at `r`, as the choice makes it: the highest score, a later row winning only by a higher one.
fn pick<'a>(ctx: Ctx<'_>, topic: Topic, r: Rating, open: &[Open<'a>]) -> Option<(&'a Key, &'a Row)> {
    let capped = ctx.scores.cap(SEAT, Some(topic)).map_or(r, |cap| r.min(cap));
    let demand = ctx.scores.demand(SEAT, Some(topic), capped);
    let scored = open.iter().map(|(key, row, monthly, quote)| {
        // A side sits on no card, so no seat of its maker raises its factor.
        ((*key, *row), scored(key, row, (*monthly, quote), demand, 0).score)
    });
    scored
        .fold(None, |best: Option<((&Key, &Row), f64)>, (c, s)| match best {
            Some((b, bs)) if bs >= s => Some((b, bs)),
            _ => Some((c, s)),
        })
        .map(|(c, _)| c)
}

// The newest task at the flip's topic and step that its two pairs haven't replayed in a match left uncancelled.
fn newest<'t>(state: &State, tasks: &'t [Task], f: &Flip<'_>) -> Option<&'t Task> {
    let pairs = f.pairs.map(pair_of);
    let fresh = |t: &&Task| !state.matches.values().any(|m| replays(m, t, &pairs));
    let at = tasks.iter().filter(|t| t.topic == f.topic && t.rating.step() == f.step).filter(fresh);
    at.fold(None, |best: Option<&Task>, t| match best {
        Some(b) if b.landed_ms >= t.landed_ms => Some(b),
        _ => Some(t),
    })
}

fn replays(m: &Match, t: &Task, [x, y]: &[Pair; 2]) -> bool {
    let same = (m.a.pair == *x && m.b.pair == *y) || (m.a.pair == *y && m.b.pair == *x);
    same && m.cancelled_ms.is_none() && m.task.card == t.card && m.task.deliverable == t.deliverable
}

fn pair_of(k: &Key) -> Pair {
    Pair { cli: k.cli, model: k.model.clone(), effort: k.effort }
}

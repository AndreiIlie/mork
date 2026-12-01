//! The Arena's suggestion (fac-836): two pairs the engine's builder choice picks at two ratings of one step; fewest
//! matches first, then the closest Elo, on the newest task at that step they haven't replayed.

use std::collections::BTreeMap;

use mork_types::arena::{Match, Pair, SEAT, Task};
use mork_types::choice::{Difficulty, Key, Rating, Row, Topic, topics};

use crate::agents::choice;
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

/// The suggestion over every builder topic's replayable tasks, or none when no unreplayed task sits at a flip.
pub fn suggest(state: &State, ctx: Ctx<'_>, tasks: &[Task]) -> Option<Suggestion> {
    let p = Poster::for_ctx(state, ctx);
    let mut best: Option<(Flip<'_>, &Task)> = None;
    for &topic in topics(SEAT) {
        for flip in flips(&p, ctx, topic) {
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

// Every two pairs the engine's builder choice picks within one step of `topic`, in the order its ratings reach them.
fn flips<'a>(p: &Poster<'_>, ctx: Ctx<'a>, topic: Topic) -> Vec<Flip<'a>> {
    let mut out = Vec::new();
    for step in 1..=5u8 {
        let mut picks: Vec<(&Key, &Row)> = Vec::new();
        for r in (0..10).filter_map(|tenth| Rating::of_tenths(step * 10 + tenth)) {
            let rated = Difficulty::Topics(BTreeMap::from([(topic, r)]));
            let pick = choice::winner(p, ctx, SEAT, &rated).and_then(|k| ctx.scores.row(k).map(|row| (k, row)));
            if let Some(pick) = pick.filter(|(k, _)| !picks.iter().any(|(x, _)| x == k)) {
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

/// Whether `m` replays `t` on the two pairs, as either side, in a match that wasn't cancelled.
pub fn replays(m: &Match, t: &Task, [x, y]: &[Pair; 2]) -> bool {
    let same = (m.a.pair == *x && m.b.pair == *y) || (m.a.pair == *y && m.b.pair == *x);
    same && m.cancelled_ms.is_none() && m.task.card == t.card && m.task.deliverable == t.deliverable
}

fn pair_of(k: &Key) -> Pair {
    Pair { cli: k.cli, model: k.model.clone(), effort: k.effort }
}

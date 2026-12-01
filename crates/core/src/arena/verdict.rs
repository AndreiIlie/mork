// The operator's verdict: both pairs' Elo move at K=32, and a side that built with every cost known blends its cost
// into its pair's price, a quarter new.

use mork_types::arena::{Match, Moved, SideName, Standing, Status, Verdict, Vote};
use mork_types::choice::Key;
use serde_json::{Value, json};

use crate::decide::{Ctx, Decision};
use crate::state::{Change, State};

const K: f64 = 32.0;

/// The score a pair at `elo` is expected to take from one at `other`: 1 / (1 + 10^((other - elo) / 400)).
pub fn expected(elo: f64, other: f64) -> f64 {
    1.0 / (1.0 + 10f64.powf((other - elo) / 400.0))
}

/// A side's standing after a verdict that scored it `score` against a pair at `other`, blending `cost` when given.
pub fn moved(before: Standing, other: f64, score: f64, cost: Option<f64>) -> Moved {
    let elo = before.elo + K * (score - expected(before.elo, other));
    let price = cost.map_or(before.price, |c| 0.25 * c + 0.75 * before.price);
    Moved { before, after: Standing { elo, price, matches: before.matches + 1 }, blended: cost.is_some() }
}

/// The operator's `arena.verdict`: A, B or a tie, once every result is in.
pub(super) fn verdict(state: &State, id: &str, word: &str, ctx: Ctx<'_>) -> Decision {
    let Some(vote) = Vote::parse(word) else {
        return Decision::invalid(format!("`{word}` isn't a verdict: a, b or tie"));
    };
    let mut m = match super::live(state, id) {
        Ok(m) => m,
        Err(refused) => return refused,
    };
    if m.status() != Status::ToJudge {
        return Decision::refused(format!(
            "{id} isn't ready for a verdict: it is given once both sides' checks and suites have ended."
        ));
    }
    let [ka, kb] = SideName::BOTH.map(|s| m.side(s).pair.key(m.task.topic));
    let (Some(ra), Some(rb)) = (standing(ctx, &ka), standing(ctx, &kb)) else {
        let topic = m.task.topic.as_str();
        return Decision::refused(format!(
            "A side's pair has no score for `builder.{topic}` now that a release dropped its row: cancel {id}."
        ));
    };
    let cost = |s: SideName| m.side(s).submission.as_ref().and_then(|s| s.blendable());
    let a = moved(ra, rb.elo, vote.score(SideName::A), cost(SideName::A));
    let b = moved(rb, ra.elo, vote.score(SideName::B), cost(SideName::B));
    m.verdict = Some(Verdict { vote, at_ms: ctx.now, a, b });
    super::judges::stop(&mut m);
    let mut d = Decision::ok(json!({"arena.verdict": {"match": id, "verdict": vote}}));
    d.changes.push(Change::PutScore(mork_types::arena::Score::of(&ka, a.after)));
    d.changes.push(Change::PutScore(mork_types::arena::Score::of(&kb, b.after)));
    d.journal("arena.verdict", None, row(&m, vote, a, b));
    let mut p = crate::post::Poster::for_ctx(state, ctx);
    super::seats::release(&mut p, id, ctx);
    p.finish(&mut d);
    super::put(m, d)
}

// A pair's score as the choice reads it: this install's row, else the shipped one.
fn standing(ctx: Ctx<'_>, key: &Key) -> Option<Standing> {
    ctx.scores.row(key).map(|r| Standing { elo: r.elo, price: r.price, matches: r.matches })
}

fn row(m: &Match, vote: Vote, a: Moved, b: Moved) -> Value {
    let side = |pair, m: Moved| json!({"pair": pair, "before": m.before, "after": m.after, "blended": m.blended});
    json!({"match": m.id, "verdict": vote, "topic": m.task.topic,
           "a": side(&m.a.pair, a), "b": side(&m.b.pair, b)})
}

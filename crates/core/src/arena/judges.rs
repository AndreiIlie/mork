// A match's judges: invited by the operator once every result is in, each pair once; advice only.

use mork_types::arena::{Judge, Judging, Match, Pair, Status};
use mork_types::config::{Cli, Effort, MODEL_CATALOG};
use serde_json::json;

use crate::decide::{Ctx, Decision};
use crate::state::State;

/// The operator's `arena.judge`: a judge on `pair` for match `id`.
pub(super) fn invite(state: &State, id: &str, (cli, model, effort): (&str, &str, &str), ctx: Ctx<'_>) -> Decision {
    let pair = match catalog_pair(cli, model, effort) {
        Ok(pair) => pair,
        Err(why) => return Decision::invalid(why),
    };
    let mut m = match super::live(state, id) {
        Ok(m) => m,
        Err(refused) => return refused,
    };
    if m.status() != Status::ToJudge {
        return Decision::refused(format!(
            "{id} isn't ready for judges: they are invited once both sides' checks and suites have ended."
        ));
    }
    if m.judges.iter().any(|j| j.pair == pair) {
        return Decision::refused(format!("{pair} is already a judge of {id}: invite each pair once."));
    }
    m.judges.push(Judge { pair: pair.clone(), invited_ms: ctx.now, state: Judging::Judging });
    let mut d = Decision::ok(json!({"arena.judge": {"match": id, "judge": pair}}));
    d.journal("arena.judge", None, json!({"match": id, "judge": pair}));
    let mut p = crate::post::Poster::for_ctx(state, ctx);
    super::seats::judge(&mut p, &m, m.judges.len());
    p.finish(&mut d);
    super::put(m, d)
}

// A pair the model catalog offers on its CLI, at an effort that model takes there.
fn catalog_pair(cli: &str, model: &str, effort: &str) -> Result<Pair, String> {
    let c = Cli::parse(cli).ok_or_else(|| format!("`{cli}` isn't a CLI: claude, codex or agy"))?;
    if !MODEL_CATALOG.iter().any(|(on, m, _)| *on == c && *m == model) {
        return Err(format!("`{model}` isn't a model the catalog offers on {cli}"));
    }
    let e = Effort::parse(effort).filter(|e| c.takes(model, *e));
    let e = e.ok_or_else(|| format!("`{effort}` isn't an effort {model} takes on {cli}"))?;
    Ok(Pair { cli: c, model: model.to_owned(), effort: e })
}

/// A judge's turn ended: its vote, or why it failed.
pub(super) fn judged(state: &State, id: &str, pair: &Pair, end: &Judging) -> Result<Match, Decision> {
    let mut m = super::live(state, id)?;
    let judge = m.judges.iter_mut().find(|j| j.pair == *pair && j.state == Judging::Judging);
    let judge = judge.ok_or_else(|| Decision::refused(format!("{id} has no judge {pair} judging")))?;
    judge.state = end.clone();
    Ok(m)
}

/// Stops every judge still judging, as the match ends.
pub(super) fn stop(m: &mut Match) {
    for j in m.judges.iter_mut().filter(|j| j.state == Judging::Judging) {
        j.state = Judging::Stopped;
    }
}

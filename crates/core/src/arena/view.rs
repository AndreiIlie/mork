//! What the Arena's reads show (fac-836): a match's sides only once both sides' results are in, even after a cancel,
//! and a side's pair, cost and time only once the verdict is given.

use std::cmp::Reverse;

use mork_types::arena::answer::{
    ArenaView, MatchRow, MatchView, Reveal, ScoreView, SideView, Suggested, TopicScores, VerdictView,
};
use mork_types::arena::{Judging, Match, Pair, SEAT, SideName, Status, Task};
use mork_types::choice::{Scores, topics};
use mork_types::config::Effort;

use crate::agents::choice::maker;
use crate::decide::Ctx;
use crate::state::State;

/// The Arena with its replayable tasks, newest landed first: the suggestion recomputed now, every match, the scores.
pub fn overview(state: &State, ctx: Ctx<'_>, tasks: Vec<Task>) -> ArenaView {
    let suggestion = super::suggest::suggest(state, ctx, &tasks);
    let mut matches: Vec<MatchRow> = state.matches.values().map(row).collect();
    matches.sort_by_key(|m| Reverse(Match::number(&m.id)));
    ArenaView {
        suggestion: suggestion.map(|s| Suggested { topic: s.task.topic, step: s.task.rating.step() }),
        matches,
        scores: scores(ctx.scores),
        tasks,
        choices: crate::agents::models::choices().collect(),
        efforts: Effort::ALL.to_vec(),
    }
}

fn row(m: &Match) -> MatchRow {
    MatchRow {
        id: m.id.clone(),
        card: m.task.card.clone(),
        name: m.task.name.clone(),
        topic: m.task.topic,
        rating: m.task.rating,
        status: m.status(),
        submitted: submitted(m),
        started_ms: m.started_ms,
        verdict: m.verdict.as_ref().map(|v| v.vote),
    }
}

fn submitted(m: &Match) -> u8 {
    u8::try_from(m.submitted()).unwrap_or(2)
}

// Each builder topic's rows as the choice reads them, highest Elo first, the table's order breaking a tie.
fn scores(scores: &Scores) -> Vec<TopicScores> {
    let topic = |topic| {
        let mut rows: Vec<_> = scores.rows(SEAT, Some(topic)).collect();
        rows.sort_by(|(_, x), (_, y)| y.elo.total_cmp(&x.elo).then(x.index.cmp(&y.index)));
        let rows = rows.into_iter().map(|(k, r)| ScoreView {
            pair: Pair { cli: k.cli, model: k.model.clone(), effort: k.effort },
            vendor: maker(&k.model).map(str::to_owned),
            elo: r.elo,
            shipped: r.shipped,
            price: r.price,
            matches: r.matches,
        });
        TopicScores { topic, rows: rows.collect() }
    };
    topics(SEAT).iter().copied().map(topic).collect()
}

/// One match as the operator may see it now.
pub fn detail(state: &State, id: &str) -> Result<MatchView, String> {
    let m = state.matches.get(id).ok_or_else(|| format!("There is no match `{id}`."))?;
    let side = |s| results_in(m).then(|| side(m, s)).flatten();
    Ok(MatchView {
        id: m.id.clone(),
        task: m.task.clone(),
        status: m.status(),
        submitted: submitted(m),
        started_ms: m.started_ms,
        a: side(SideName::A),
        b: side(SideName::B),
        judges: m.judges.clone(),
        verdict: m.verdict.as_ref().map(|v| VerdictView { vote: v.vote, at_ms: v.at_ms }),
        cancelled_ms: m.cancelled_ms,
    })
}

// Both sides' checks and suites have ended, so neither's finishing order shows by what it carries.
fn results_in(m: &Match) -> bool {
    m.a.results_in() && m.b.results_in()
}

fn side(m: &Match, s: SideName) -> Option<SideView> {
    let side = m.side(s);
    let sub = side.submission.as_ref()?;
    let revealed = m.verdict.as_ref().map(|v| Reveal {
        pair: side.pair.clone(),
        cost_micros: sub.cost_micros,
        cost_unknown: sub.cost_unknown,
        ms: sub.ms,
        moved: if s == SideName::A { v.a } else { v.b },
    });
    Some(SideView {
        end: sub.end,
        committed: sub.head.is_some(),
        files: sub.files,
        added: sub.added,
        removed: sub.removed,
        checks: side.checks.clone(),
        suite: side.suite.clone(),
        revealed,
    })
}

/// How many matches wait for the operator's verdict.
pub fn to_judge(state: &State) -> u64 {
    let n = state.matches.values().filter(|m| m.status() == Status::ToJudge).count();
    u64::try_from(n).unwrap_or(u64::MAX)
}

/// Grows with every change the Arena pages show, and only then: a match started, a side submitted, a status reached,
/// a judge invited or settled. Each term only grows, so no two changes cancel out, and none tells which side moved.
pub fn changes(state: &State) -> u64 {
    let of = |m: &Match| {
        // Its statuses in the one order a match moves through them, a cancel from any.
        let status = match m.status() {
            Status::Building => 0,
            Status::Checking => 1,
            Status::ToJudge => 2,
            Status::Judged => 3,
            Status::Cancelled => 4,
        };
        let settled = m.judges.iter().filter(|j| j.state != Judging::Judging).count();
        1 + m.submitted() + status + m.judges.len() + settled
    };
    u64::try_from(state.matches.values().map(of).sum::<usize>()).unwrap_or(u64::MAX)
}

/// What `arena.diff` reads of a side: its project, the start commit and its captured head's ref, none when it
/// committed nothing; refused until both sides' results are in.
pub fn diffed(state: &State, id: &str, side: &str) -> Result<Diffed, String> {
    let m = state.matches.get(id).ok_or_else(|| format!("There is no match `{id}`."))?;
    let s = SideName::parse(side).ok_or_else(|| format!("`{side}` isn't a side: write `a` or `b`."))?;
    if !results_in(m) {
        return Err(format!("{id}'s changes show once both sides' checks and suites have ended."));
    }
    let committed = m.side(s).submission.as_ref().is_some_and(|sub| sub.head.is_some());
    let head = committed.then(|| mork_types::arena::head_ref(id, s));
    Ok(Diffed { project: m.task.project.as_str().to_owned(), start: m.task.start.clone(), head })
}

/// A side's changes to read from its project's mirror.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diffed {
    pub project: String,
    pub start: String,
    /// Its captured head's ref; none when it committed nothing.
    pub head: Option<String>,
}

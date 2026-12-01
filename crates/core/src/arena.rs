//! The Arena (fac-836): a match's pure transitions, from its resolved start through each side's submission and
//! results to the operator's verdict or cancel. Nothing here names a side's pair to anyone before the verdict.

mod judges;
pub(crate) mod runs;
pub(crate) mod seats;
pub mod suggest;
mod verdict;
pub mod view;
pub(crate) mod work;

use mork_types::Command;
use mork_types::arena::{Checks, Judging, Match, Pair, Side, SideName, Status, Submission, Suite, Task};
use serde_json::json;

pub use verdict::{expected, moved};

use crate::decide::{Ctx, Decision};
use crate::state::{Change, State};

/// What the engine feeds a match: its resolved start, each side's submission and results, and a judge's end.
#[derive(Debug, Clone, PartialEq)]
pub enum Step {
    /// `arena.start`, resolved by the engine: the task, the two pairs as drawn, A first, and the request both get.
    Start { task: Task, a: Pair, b: Pair, request: String },
    /// A side's first ended turn, its head captured.
    Submitted { id: String, side: SideName, submission: Submission },
    /// A side's checks ended, or couldn't run.
    Checked { id: String, side: SideName, checks: Checks },
    /// A side's suite ended, or couldn't run.
    Tested { id: String, side: SideName, suite: Suite },
    /// A judge's turn ended: its vote and reason, or why it failed.
    Judged { id: String, judge: Pair, state: Judging },
}

/// Decides one step of a match.
pub fn step(state: &State, step: &Step, ctx: Ctx<'_>) -> Decision {
    if let Step::Start { task, a, b, request } = step {
        return start(state, task, (a, b), request, ctx);
    }
    let m = step.id().and_then(|id| state.matches.get(id));
    on(m, step).map_or_else(|refused| refused, |m| put(m, Decision::default()))
}

impl Step {
    /// The match it is a step of; none for a start, whose match is still to be numbered.
    pub fn id(&self) -> Option<&str> {
        match self {
            Self::Start { .. } => None,
            Self::Submitted { id, .. }
            | Self::Checked { id, .. }
            | Self::Tested { id, .. }
            | Self::Judged { id, .. } => Some(id),
        }
    }
}

// A step of the match as it now stands, `m`: a later step in the same decision reads what an earlier one put.
pub(crate) fn on(m: Option<&Match>, step: &Step) -> Result<Match, Decision> {
    match step {
        Step::Start { .. } => Err(Decision::refused("a match starts by its own step")),
        Step::Submitted { id, side, submission } => submitted(live_match(m, id)?, id, *side, submission),
        Step::Checked { id, side, checks } => checked(live_match(m, id)?, id, *side, checks),
        Step::Tested { id, side, suite } => tested(live_match(m, id)?, id, *side, suite),
        Step::Judged { id, judge, state: judging } => judges::judged(live_match(m, id)?, id, judge, judging),
    }
}

/// Decides an operator's `arena.judge`, `arena.verdict` or `arena.cancel`; the engine answers the Arena's others.
pub fn command(state: &State, cmd: &Command, ctx: Ctx<'_>) -> Decision {
    if let Command::ArenaJudge { of, cli, model, effort } = cmd {
        judges::invite(state, of, (cli, model, effort), ctx)
    } else if let Command::ArenaVerdict { of, verdict } = cmd {
        verdict::verdict(state, of, verdict, ctx)
    } else if let Command::ArenaCancel { of } = cmd {
        cancel(state, of, ctx)
    } else {
        Decision::refused(format!("`{}` isn't decided here", cmd.name()))
    }
}

// A new match, numbered after every match there has been; neither pair is named in a refusal, as the suggestion's
// pairs stay hidden.
fn start(state: &State, task: &Task, (a, b): (&Pair, &Pair), request: &str, ctx: Ctx<'_>) -> Decision {
    if a == b {
        return Decision::refused("Both sides hold the same model and effort: pick two different pairs.");
    }
    if [a, b].iter().any(|p| !mork_types::config::offered(p.cli, &p.model)) {
        return Decision::refused("A pair's model is one the model catalog no longer offers on its CLI: pick another.");
    }
    let standing = |p: &Pair| verdict::standing(ctx, &p.key(task.topic));
    let (Some(at_a), Some(at_b)) = (standing(a), standing(b)) else {
        let topic = task.topic.as_str();
        return Decision::refused(format!("A pair has no score for `builder.{topic}`: pick pairs scored for it."));
    };
    let n = state.matches.keys().filter_map(|id| Match::number(id)).max().map_or(1, |n| n + 1);
    let id = Match::id_of(n);
    let m = Match {
        id: id.clone(),
        task: task.clone(),
        started_ms: ctx.now,
        a: Side::new(a.clone(), at_a),
        b: Side::new(b.clone(), at_b),
        judges: Vec::new(),
        verdict: None,
        cancelled_ms: None,
    };
    let mut d = Decision::ok(json!({"arena.start": {"match": id}}));
    let what = json!({"match": id, "card": task.card, "deliverable": task.deliverable, "start": task.start,
                      "topic": task.topic, "rating": task.rating, "a": a, "b": b});
    d.journal("arena.start", None, what);
    let mut p = crate::post::Poster::for_ctx(state, ctx);
    seats::sides(&mut p, &m, request, ctx);
    p.finish(&mut d);
    put(m, d)
}

fn submitted(mut m: Match, id: &str, side: SideName, submission: &Submission) -> Result<Match, Decision> {
    if m.side(side).submission.is_some() {
        return Err(Decision::refused(format!("{id}'s side {} has already submitted", side.as_str())));
    }
    m.side_mut(side).submission = Some(submission.clone());
    Ok(m)
}

fn checked(mut m: Match, id: &str, side: SideName, checks: &Checks) -> Result<Match, Decision> {
    let s = m.side_mut(side);
    if s.submission.as_ref().is_none_or(|s| s.head.is_none()) || s.checks.is_some() {
        return Err(Decision::refused(format!("{id}'s side {} has no head waiting for checks", side.as_str())));
    }
    s.checks = Some(checks.clone());
    Ok(m)
}

fn tested(mut m: Match, id: &str, side: SideName, suite: &Suite) -> Result<Match, Decision> {
    let s = m.side_mut(side);
    if s.checks.is_none() || s.suite.is_some() {
        return Err(Decision::refused(format!("{id}'s side {} has no head waiting for its suite", side.as_str())));
    }
    s.suite = Some(suite.clone());
    // Its runs are over: a cut among them counts no more.
    s.cut = false;
    Ok(m)
}

fn cancel(state: &State, id: &str, ctx: Ctx<'_>) -> Decision {
    let mut m = match live(state, id) {
        Ok(m) => m,
        Err(refused) => return refused,
    };
    m.cancelled_ms = Some(ctx.now);
    judges::stop(&mut m);
    let mut d = Decision::ok(json!({"arena.cancel": {"match": id}}));
    d.journal("arena.cancel", None, json!({"match": id}));
    let mut p = crate::post::Poster::for_ctx(state, ctx);
    // Put first: a slot its release frees goes to no waiting run of its own.
    p.other.push(Change::PutMatch(Box::new(m)));
    seats::release(&mut p, id, ctx);
    p.finish(&mut d);
    d
}

/// Whether a match still runs: neither judged nor cancelled, so its seats and clones stay.
pub fn running(m: &Match) -> bool {
    seats::live(m)
}

// The match of `id`, unless it has ended: judged or cancelled.
fn live(state: &State, id: &str) -> Result<Match, Decision> {
    live_match(state.matches.get(id), id)
}

fn live_match(m: Option<&Match>, id: &str) -> Result<Match, Decision> {
    let m = m.ok_or_else(|| Decision::refused(format!("There is no match `{id}`.")))?;
    match m.status() {
        Status::Judged => Err(Decision::refused(format!("{id} is judged."))),
        Status::Cancelled => Err(Decision::refused(format!("{id} was cancelled."))),
        Status::Building | Status::Checking | Status::ToJudge => Ok(m.clone()),
    }
}

fn put(m: Match, mut d: Decision) -> Decision {
    d.changes.insert(0, Change::PutMatch(Box::new(m)));
    d
}

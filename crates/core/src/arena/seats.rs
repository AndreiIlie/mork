// A match's seats (fac-836): its two sides, each in its own clone, and the judges the operator invites. They reach
// nobody, run on pairs fixed for the match, and leave with no closing turn when the match ends.

use std::fmt::Write as _;

use mork_types::Command;
use mork_types::arena::{
    self, Checks, End, Judging, Match, Pair, Seat, Side, SideName, Status, Submission, Suite, Vote,
};
use mork_types::protocol::ErrorBody;
use mork_types::reply::{Outcome, Reply, Role};
use mork_types::state::{Agent, AgentStatus, Choice, MessageKind, Sender, Settlement};
use mork_types::work::{ArenaWork, Purpose};
use mork_types::{AgentKey, PlaceId, SeatName};
use serde_json::json;

use crate::decide::Ctx;
use crate::messages::places::Who;
use crate::post::Poster;
use crate::state::{Change, State};

/// Who chose an Arena seat's pair: never the engine, so a closed pool or a reached limit makes it wait.
pub const BY: &str = "arena";

fn who(id: &str, seat: Seat) -> Who {
    let key = arena::seat_key(id, seat);
    // A side runs on the builder seat's settings, a judge on the reviewer's: no settings of their own.
    let (name, role) = match seat {
        Seat::Side(_) => (arena::SEAT, Role::Side),
        Seat::Judge(_) => ("reviewer", Role::Judge),
    };
    Who { key: AgentKey::new(key.as_str()), seat: SeatName::new(name), role, place: PlaceId::new(key) }
}

fn seated(p: &mut Poster<'_>, who: &Who, pair: &Pair, request: &str) {
    let mut a = crate::post::new_agent(who);
    a.choice = Some(Choice { cli: pair.cli, model: pair.model.clone(), effort: pair.effort, by: BY.into() });
    p.put_agent(a);
    let name = who.key.as_str().rsplit('/').next().unwrap_or_default().to_owned();
    p.post(who.place.as_str(), Sender::Engine, Some(&name), MessageKind::Request, "", request);
    p.wake(who, &Sender::Engine);
}

fn work(p: &mut Poster<'_>, id: &str, side: SideName, work: ArenaWork, ctx: Ctx<'_>) {
    crate::queue::leases::start_job(p, Purpose::Arena { id: id.to_owned(), side, work }, ctx);
}

/// A new match's sides: each seated on its pair with the task's request, its turn held until its clone is made.
pub(crate) fn sides(p: &mut Poster<'_>, m: &Match, request: &str, ctx: Ctx<'_>) {
    for s in SideName::BOTH {
        seated(p, &who(&m.id, Seat::Side(s)), &m.side(s).pair, request);
        work(p, &m.id, s, ArenaWork::Clone, ctx);
    }
}

/// The `n`th judge of a match, seated on its pair with each side's results and the sides' task.
pub(crate) fn judge(p: &mut Poster<'_>, m: &Match, n: usize) {
    let Some(j) = n.checked_sub(1).and_then(|i| m.judges.get(i)) else { return };
    let request = judge_request(p.state, m);
    seated(p, &who(&m.id, Seat::Judge(n)), &j.pair, &request);
}

/// Whether an Arena side's turn waits for its clone or its install, owed or running.
pub(crate) fn waits(state: &State, a: &Agent) -> bool {
    let Some((id, Seat::Side(side))) = arena::seat_of(a.key.as_str()) else { return false };
    let making = |x: &Purpose| matches!(x, Purpose::Arena { id: i, side: s, work: ArenaWork::Clone | ArenaWork::Install } if i == id && *s == side);
    state.owed_work.values().any(making)
        || state.jobs.values().any(|j| j.settled.is_none() && j.purpose.as_ref().is_some_and(making))
}

/// An Arena seat's accepted reply: a side's first ended turn, or a judge's vote with its reason.
pub(crate) fn replied(p: &mut Poster<'_>, a: &mut Agent, r: &Reply, ctx: Ctx<'_>) {
    let end = match r.outcome {
        Outcome::Built => Ok(End::Built),
        Outcome::Blocked => Ok(End::Blocked),
        Outcome::VoteA => Err(Vote::A),
        Outcome::VoteB => Err(Vote::B),
        Outcome::Tie => Err(Vote::Tie),
        Outcome::Working
        | Outcome::BriefReady
        | Outcome::ReviewPass
        | Outcome::ReviewFail
        | Outcome::ReportReady
        | Outcome::Reported
        | Outcome::None => return,
    };
    match end {
        Ok(end) => side_ended(p, a, end, ctx),
        Err(vote) => judge_ended(p, a, Judging::Voted { vote, reason: r.hand.message.trim().to_owned() }),
    }
}

/// An Arena seat's turn settled: one that failed, or was cut a second time in a row, with no retry owed ends its
/// side's run, its head still captured, or its judge; neither raises an ask.
pub(crate) fn settled(p: &mut Poster<'_>, a: &mut Agent, how: &Settlement, ctx: Ctx<'_>) {
    let why = if let Settlement::Failed { words } = how
        && matches!(a.status, AgentStatus::Error { .. })
    {
        words.lines().next().unwrap_or_default().to_owned()
    } else if matches!(how, Settlement::Cut) && matches!(a.status, AgentStatus::Cut) {
        "its turn was cut twice in a row".to_owned()
    } else {
        return;
    };
    if a.owed.is_some() {
        return;
    }
    if a.role == Role::Side {
        side_ended(p, a, End::Failed, ctx);
    } else {
        judge_ended(p, a, Judging::Failed { why });
    }
}

// Its seat is done: nobody answers it, so no turn follows; its head is captured, once.
fn side_ended(p: &mut Poster<'_>, a: &mut Agent, end: End, ctx: Ctx<'_>) {
    a.owed = None;
    a.wake_after = false;
    let Some((id, Seat::Side(side))) = arena::seat_of(a.key.as_str()) else { return };
    let capturing = |x: &Purpose| matches!(x, Purpose::Arena { id: i, side: s, work: ArenaWork::Capture { .. } } if i == id && *s == side);
    if p.state.owed_work.values().any(capturing)
        || p.state.jobs.values().any(|j| j.purpose.as_ref().is_some_and(capturing))
    {
        return;
    }
    if current(p, id).is_some_and(|m| live(&m) && m.side(side).submission.is_none()) {
        work(p, id, side, ArenaWork::Capture { end }, ctx);
    }
}

// Its vote, or why it failed, as `Step::Judged` puts it: a pair is a match's judge once, so its seat names it.
fn judge_ended(p: &mut Poster<'_>, a: &mut Agent, judging: Judging) {
    a.owed = None;
    a.wake_after = false;
    let Some((id, Seat::Judge(n))) = arena::seat_of(a.key.as_str()) else { return };
    let judge = p.state.matches.get(id).and_then(|m| m.judges.get(n.checked_sub(1)?)).map(|j| j.pair.clone());
    let Some(judge) = judge else { return };
    let row = json!({"match": id, "judge": n, "state": judging});
    if stepped(p, &super::Step::Judged { id: id.to_owned(), judge, state: judging }) {
        p.journal("arena.judged", None, row);
    }
}

/// A match ended: its seats leave with no closing turn, their running turns and owed work stopped.
pub(crate) fn release(p: &mut Poster<'_>, id: &str, ctx: Ctx<'_>) {
    let prefix = format!("{}/{id}/", arena::SEATS);
    let of_match = |owner: &str, purpose: Option<&Purpose>| {
        owner.starts_with(&prefix) || matches!(purpose, Some(Purpose::Arena { id: i, .. }) if i == id)
    };
    let running: Vec<_> = (p.state.jobs.values())
        .filter(|j| j.settled.is_none() && of_match(j.owner.as_str(), j.purpose.as_ref()))
        .cloned()
        .collect();
    for job in running {
        crate::lifecycle::stops::stop_job(p, job);
    }
    let owed: Vec<String> =
        (p.state.owed_work.iter()).filter(|(_, x)| of_match("", Some(x))).map(|(k, _)| k.clone()).collect();
    for key in owed {
        p.other.push(Change::RemoveOwedWork { key });
    }
    super::runs::released(p, id, ctx);
    let seats: Vec<AgentKey> = p.state.agents.keys().filter(|k| k.as_str().starts_with(&prefix)).cloned().collect();
    for key in seats {
        p.remove_agent(&key);
    }
}

/// An Arena side or judge sends nothing but its own test runs: no record of the card it replays reaches it.
pub(crate) fn sealed(state: &State, from: &Sender, cmd: &Command) -> Option<ErrorBody> {
    let Sender::Agent(key) = from else { return None };
    let sealed = state.agents.get(key).is_some_and(|a| a.role.arena()) || arena::seat_of(key.as_str()).is_some();
    let runs = matches!(cmd, Command::TestLease { kind, .. } if kind == "run" || kind == "file")
        || matches!(cmd, Command::TestResume { .. } | Command::TestDone { .. });
    (sealed && !runs).then(|| {
        ErrorBody::new(
            mork_types::protocol::ErrorCode::Buzz,
            format!(
                "An Arena seat sends no `{}`: it sends only `mork test --run` and `--file`, `mork ctl search` and a command's help.",
                cmd.name()
            ),
        )
    })
}

/// A match as this decision has it: its latest `PutMatch`, else the state's.
pub(crate) fn current(p: &Poster<'_>, id: &str) -> Option<Match> {
    let put = p
        .other
        .iter()
        .rev()
        .find_map(|c| if let Change::PutMatch(m) = c { Some(m).filter(|m| m.id == id) } else { None });
    let put = put.map(|m| (**m).clone());
    put.or_else(|| p.state.matches.get(id).cloned())
}

/// Whether a match still runs: neither judged nor cancelled.
pub(crate) fn live(m: &Match) -> bool {
    matches!(m.status(), Status::Building | Status::Checking | Status::ToJudge)
}

/// A side that couldn't build: its clone or install failed, so it ends with nothing committed.
pub(crate) fn unmade(p: &mut Poster<'_>, id: &str, side: SideName, why: &str, ctx: Ctx<'_>) {
    p.remove_agent(&AgentKey::new(arena::seat_key(id, Seat::Side(side))));
    let none = Submission {
        end: End::Failed,
        head: None,
        files: 0,
        added: 0,
        removed: 0,
        cost_micros: 0,
        cost_unknown: false,
        ms: 0,
    };
    submit(p, id, side, none, ctx);
    p.journal("arena.unmade", None, json!({"match": id, "side": side, "why": why}));
}

/// A side's submission onto its match, as `Step::Submitted` puts it: once, while the match runs. A committed head's
/// checks and suite start on it; with nothing committed neither runs.
pub(crate) fn submit(p: &mut Poster<'_>, id: &str, side: SideName, submission: Submission, ctx: Ctx<'_>) {
    let head = submission.head.is_some();
    if stepped(p, &super::Step::Submitted { id: id.to_owned(), side, submission }) {
        p.journal("arena.submitted", None, json!({"match": id, "side": side}));
        if head {
            super::runs::begin(p, id, side, ctx);
        }
    }
}

/// A match's step decided on the match as this decision has it, and put; false when the match refused it.
pub(crate) fn stepped(p: &mut Poster<'_>, step: &super::Step) -> bool {
    let Some(id) = step.id() else { return false };
    match super::on(current(p, id).as_ref(), step) {
        Ok(m) => {
            p.other.push(Change::PutMatch(Box::new(m)));
            true
        }
        Err(_) => false,
    }
}

// What a judge reads: where each side's clone is, what it submitted and its results, then the task both were given.
fn judge_request(state: &State, m: &Match) -> String {
    let mut out = format!(
        "Judge {}: which side built this deliverable better. Both started from commit {}, each in a clone of its own: \
         side A's is `a/` and side B's is `b/`, in the folder you start in. Read both; write neither.\n",
        m.id, m.task.start
    );
    for s in SideName::BOTH {
        let _ = write!(out, "\n## Side {}\n\n{}", s.as_str().to_uppercase(), results(m.side(s)));
    }
    let place = arena::seat_key(&m.id, Seat::Side(SideName::A));
    let task = state.messages_in(&place).find(|m| m.from == Sender::Engine && m.kind == MessageKind::Request);
    let _ = write!(out, "\n## The task both sides were given\n\n{}\n", task.map_or("", |t| t.text.trim()));
    out
}

fn results(s: &Side) -> String {
    let Some(sub) = &s.submission else { return "It submitted nothing.\n".into() };
    let end = match sub.end {
        End::Built => "built",
        End::Blocked => "blocked",
        End::Failed => "failed",
    };
    let Some(head) = &sub.head else { return format!("It ended {end} with nothing committed.\n") };
    let mut out = format!(
        "It ended {end} at head {head}: {} files, {} lines added, {} removed.\n",
        sub.files, sub.added, sub.removed
    );
    match &s.checks {
        Some(Checks::Ran { passed: true, .. }) => out.push_str("Checks: passed.\n"),
        Some(Checks::Ran { findings, .. }) => {
            out.push_str("Checks: failed.\n");
            out.extend(findings.iter().map(|f| format!("- {}: {}\n", f.at, f.words)));
        }
        Some(Checks::Unrun { why }) => {
            let _ = writeln!(out, "Checks: couldn't run: {why}");
        }
        None => out.push_str("Checks: none.\n"),
    }
    match &s.suite {
        Some(Suite::Ran { passed: true, .. }) => out.push_str("Suite: passed.\n"),
        Some(Suite::Ran { failures, tail, .. }) => {
            out.push_str("Suite: failed.\n");
            out.extend(failures.iter().map(|f| format!("- {f}\n")));
            if !tail.is_empty() {
                let _ = writeln!(out, "Its last lines, as it named no failing test:\n```\n{}\n```", tail.join("\n"));
            }
        }
        Some(Suite::Unrun { why }) => {
            let _ = writeln!(out, "Suite: couldn't run: {why}");
        }
        None => out.push_str("Suite: none.\n"),
    }
    out
}

// An Arena side's checks and suite (fac-836), run as the merge train runs a candidate's in a fresh clone of its head:
// a card's waiting run takes a free slot first, and a cut job runs once more from a fresh clone.

use mork_types::arena::{self, CheckFinding, Checks, Seat, SideName, Suite};
use mork_types::lease::{Lease, LeaseKind};
use mork_types::work::{ArenaRun, ArenaWork, CheckRun, Purpose};
use mork_types::{AgentKey, LeaseId};
use serde_json::{Value, json};

use super::{Step, seats};
use crate::decide::{Ctx, Intent, JobEnd};
use crate::post::Poster;
use crate::queue::leases;
use crate::queue::runs::Owed;
use crate::state::Change;

fn purpose(id: &str, side: SideName, work: ArenaWork) -> Purpose {
    Purpose::Arena { id: id.to_owned(), side, work }
}

// The engine's lease for a side's runs, held while one runs and freed as it ends.
fn lease_id(id: &str, side: SideName) -> LeaseId {
    LeaseId::new(format!("{}-{}", leases::ENGINE, arena::seat_key(id, Seat::Side(side))))
}

/// A side's head captured: its runs' clone is made first, taking no slot, owed the suite's command as it is now,
/// whatever a reload sets after (M4.11).
pub(super) fn begin(p: &mut Poster<'_>, id: &str, side: SideName, ctx: Ctx<'_>) {
    let project = seats::current(p, id).map(|m| m.task.project).unwrap_or_default();
    let test = ctx.config.projects.get(&project).map(|x| x.test.clone()).filter(|t| !t.trim().is_empty());
    leases::start_job(p, purpose(id, side, ArenaWork::RunClone { test }), ctx);
}

// The suite's command a side's runs were owed.
fn owed(work: &ArenaWork) -> Option<String> {
    match work {
        ArenaWork::RunClone { test } | ArenaWork::Run { test } => test.clone(),
        ArenaWork::Walls { test, .. } => Some(test.clone()),
        ArenaWork::Clone | ArenaWork::Install | ArenaWork::Capture { .. } => None,
    }
}

/// A side's run takes a test slot only while no card's run waits for one of its project or the machine; else it waits
/// on its side.
pub(crate) fn slot(p: &mut Poster<'_>, id: &str, side: SideName, work: &ArenaWork, ctx: Ctx<'_>) {
    let Some(mut m) = seats::current(p, id).filter(seats::live) else { return };
    let project = m.task.project.clone();
    let lease = lease_id(id, side);
    let held = leases::live(p).contains_key(&lease);
    let waits = !held && (leases::no_slot(p, project.as_str(), None, ctx).is_some() || cards_wait(p, &project, ctx));
    let waiting = waits.then(|| work.clone());
    if m.side(side).waiting != waiting {
        m.side_mut(side).waiting = waiting;
        p.other.push(Change::PutMatch(Box::new(m)));
    }
    if waits {
        return;
    }
    if !held {
        let holder = AgentKey::new(leases::ENGINE);
        let l = Lease { id: lease, project, card: None, holder, kind: LeaseKind::Suite, reclaim_by: None };
        leases::grant(p, l);
    }
    p.intent(Intent::StartJob { purpose: purpose(id, side, work.clone()) });
}

// A live card whose engine run waits for a slot it goes first to: one of the project, or one of another project held
// back by the machine's runs alone, which a side's run would take.
fn cards_wait(p: &Poster<'_>, project: &mork_types::ProjectId, ctx: Ctx<'_>) -> bool {
    let ids: Vec<_> = p.state.cards.keys().cloned().collect();
    let waiting = ids.iter().filter_map(|id| p.card(id)).filter(|c| c.stage.is_live() && !c.paused);
    waiting.filter(|c| c.gates.slot_wait.is_some()).any(|c| {
        c.project == *project
            || matches!(leases::no_slot(p, c.project.as_str(), Some(&c.id), ctx), None | Some(leases::MACHINE_TAKEN))
    })
}

/// After the cards' waiting runs, each live match's waiting run asks for a slot again.
pub(crate) fn start_waiting(p: &mut Poster<'_>, ctx: Ctx<'_>) {
    let waits = |m: &arena::Match| seats::live(m) && SideName::BOTH.iter().any(|s| m.side(*s).waiting.is_some());
    let ids: Vec<String> = p.state.matches.values().filter(|m| waits(m)).map(|m| m.id.clone()).collect();
    for id in ids {
        for side in SideName::BOTH {
            let work = seats::current(p, &id).and_then(|m| m.side(side).waiting.clone());
            if let Some(work) = work {
                slot(p, &id, side, &work, ctx);
            }
        }
    }
}

/// A run's job ended: its slot is freed first, so a card's waiting run goes before the side's next one.
pub(super) fn freed(p: &mut Poster<'_>, id: &str, side: SideName, ctx: Ctx<'_>) {
    let lease = lease_id(id, side);
    if leases::live(p).contains_key(&lease) {
        p.journal("lease.done", None, json!({"lease": lease}));
        leases::free(p, lease.as_str(), ctx);
    }
}

/// A match ended: a lease no running job of its sides holds goes now; a stopped job's goes as it ends.
pub(super) fn released(p: &mut Poster<'_>, id: &str, ctx: Ctx<'_>) {
    for side in SideName::BOTH {
        let runs = |x: &Purpose| {
            matches!(x, Purpose::Arena { id: i, side: s, work: ArenaWork::Run { .. } | ArenaWork::Walls { .. } }
                if i == id && *s == side)
        };
        let running = p.state.jobs.values().any(|j| j.settled.is_none() && j.purpose.as_ref().is_some_and(runs));
        if !running {
            freed(p, id, side, ctx);
        }
    }
}

/// A run's job ended: what it found goes onto its side and the next run starts; a cut job runs once more from a fresh
/// clone, as what it left there could hold its retry; any other end without a result is why its sections couldn't run.
pub(super) fn ended(p: &mut Poster<'_>, (id, side, work): (&str, SideName, &ArenaWork), end: &JobEnd, ctx: Ctx<'_>) {
    let Some(mut m) = seats::current(p, id) else { return };
    let cut = matches!(end, JobEnd::Cut { .. });
    let s = m.side_mut(side);
    let again = cut && !s.cut;
    // Marked from a cut until its suite lands, through the fresh clone and runs between: a second cut ends it.
    let mark = if cut { again } else { s.cut };
    let changed = s.cut != mark || (again && s.checks.is_some());
    s.cut = mark;
    if again {
        // Its retry runs its checks and its walled suite again: their results replace those the runs before gave.
        s.checks = None;
    }
    if changed {
        p.other.push(Change::PutMatch(Box::new(m)));
    }
    let why = match end {
        JobEnd::Finished { reply: Ok(v), .. } => return found(p, (id, side, work), v, ctx),
        JobEnd::Cut { .. } if again => {
            return leases::start_job(p, purpose(id, side, ArenaWork::RunClone { test: owed(work) }), ctx);
        }
        JobEnd::Cut { .. } => "it was cut twice in a row".to_owned(),
        JobEnd::Finished { reply: Err(words), .. } | JobEnd::Failed { words } => {
            words.lines().next().unwrap_or_default().to_owned()
        }
        JobEnd::Stopped => "it was stopped".to_owned(),
    };
    unrun(p, (id, side, work), &why);
}

fn found(p: &mut Poster<'_>, (id, side, work): (&str, SideName, &ArenaWork), v: &Value, ctx: Ctx<'_>) {
    match work {
        ArenaWork::RunClone { test } => {
            leases::start_job(p, purpose(id, side, ArenaWork::Run { test: test.clone() }), ctx);
        }
        ArenaWork::Run { .. } | ArenaWork::Walls { .. } => match serde_json::from_value::<ArenaRun>(v.clone()) {
            Ok(r) => ran(p, (id, side, work), &r, ctx),
            Err(e) => unrun(p, (id, side, work), &format!("its result isn't valid: {e}")),
        },
        ArenaWork::Clone | ArenaWork::Install | ArenaWork::Capture { .. } => {}
    }
}

// What a run found, judged as the train judges a candidate's: a passed suite owes what the train's would before it
// counts, its wall tests under its command and with the walled run's count kept for them, or its walled phase again.
fn ran(p: &mut Poster<'_>, (id, side, work): (&str, SideName, &ArenaWork), r: &ArenaRun, ctx: Ctx<'_>) {
    let Some(m) = seats::current(p, id) else { return };
    let project = m.task.project.as_str();
    if let Some(why) = discarded(r) {
        return unrun(p, (id, side, work), &why);
    }
    let mut suite = suite_of(project, r, ctx);
    let next = match &suite {
        Suite::Ran { passed: true, .. } => {
            let walls = matches!(work, ArenaWork::Walls { .. });
            crate::queue::runs::after_pass(project, walls, r.run.phase.as_deref(), ctx)
        }
        Suite::Ran { passed: false, .. } | Suite::Unrun { .. } => Owed::Nothing,
    };
    match (next, work, &suite) {
        (Owed::Walled, _, _) => return walled_again(p, (id, side), owed(work), ctx),
        (Owed::WallTests, ArenaWork::Run { test: Some(test) }, Suite::Ran { tests, .. }) => {
            let walls = ArenaWork::Walls { test: test.clone(), tests: *tests };
            results(p, (id, side), Some(checks_of(project, r.run.checks.as_ref(), ctx)), None);
            return leases::start_job(p, purpose(id, side, walls), ctx);
        }
        _ => {}
    }
    if let ArenaWork::Walls { tests, .. } = work {
        if let Suite::Ran { tests: count, .. } = &mut suite {
            *count = *tests;
        }
        return results(p, (id, side), None, Some(suite));
    }
    results(p, (id, side), Some(checks_of(project, r.run.checks.as_ref(), ctx)), Some(suite));
}

// Its walled phase again in the same runs' clone, before its wall tests, as the train runs it: the run before reports
// nothing, and checks a wall-test run's walled run gave make way for the new run's.
fn walled_again(p: &mut Poster<'_>, (id, side): (&str, SideName), test: Option<String>, ctx: Ctx<'_>) {
    if let Some(mut m) = seats::current(p, id).filter(|m| m.side(side).checks.is_some()) {
        m.side_mut(side).checks = None;
        p.other.push(Change::PutMatch(Box::new(m)));
    }
    leases::start_job(p, purpose(id, side, ArenaWork::Run { test }), ctx);
}

// Why a run tells nothing of what it owed: its checks untrusted as it was launched, so nothing ran (4.7.2), its
// install failed, or its clone wasn't its head's alone around it.
fn discarded(r: &ArenaRun) -> Option<String> {
    let launched = r.run.before.head.is_some();
    if let (false, Some(Err(why))) = (launched, r.run.checks.as_ref().map(crate::lifecycle::gates::verdict)) {
        return Some(format!("nothing ran, as its checks can't be trusted: {why}"));
    }
    if r.install_failed {
        let exit = r.run.exit.map_or("a signal ended it".to_owned(), |e| format!("exit {e}"));
        return Some(format!("the install failed ({exit}): {}", crate::queue::runs::tail(&r.run.output)));
    }
    let tree = r.run.before.tree.as_deref().unwrap_or_default();
    let unchanged = crate::queue::runs::unchanged(&r.run, &r.run.head, tree);
    unchanged.err().map(|why| format!("its run's result is discarded: {why}"))
}

// The checks by the gate's rules (4.7.5): passed, their located findings, or why they can't be trusted.
fn checks_of(project: &str, run: Option<&CheckRun>, ctx: Ctx<'_>) -> Checks {
    let Some(run) = run else {
        let has = ctx.config.projects.get(project).is_some_and(|p| p.checks.is_some());
        let why = if has { "they didn't run".to_owned() } else { format!("{project} has no checks") };
        return Checks::Unrun { why };
    };
    match crate::lifecycle::gates::verdict(run) {
        Ok(0) => Checks::Ran { passed: true, findings: Vec::new() },
        Ok(_) => Checks::Ran { passed: false, findings: findings(run) },
        Err(why) => Checks::Unrun { why: format!("they can't be trusted: {why}") },
    }
}

// Each finding as `<file>:<line>` and its summary.
fn findings(run: &CheckRun) -> Vec<CheckFinding> {
    let all = run.report.as_ref().and_then(|r| r.get("findings")).and_then(Value::as_array);
    let words = |f: &Value, k: &str| f.get(k).map(|v| v.as_str().map_or_else(|| v.to_string(), str::to_owned));
    let at = |f: &Value| {
        let file = words(f, "file").unwrap_or_default();
        match f.get("line").and_then(Value::as_i64).filter(|l| *l > 0) {
            Some(line) => format!("{file}:{line}"),
            None => file,
        }
    };
    let finding = |f: &Value| CheckFinding { at: at(f), words: words(f, "summary").unwrap_or_default() };
    all.into_iter().flatten().map(finding).collect()
}

// The suite: passed, failed with its rows, or why it couldn't run (a missing runtime, a signal, an infrastructure
// exit, or no suite configured).
fn suite_of(project: &str, r: &ArenaRun, ctx: Ctx<'_>) -> Suite {
    if let Some(why) = crate::queue::runs::infra(project, &r.run, ctx) {
        return Suite::Unrun { why };
    }
    match (r.run.ran, r.run.exit) {
        (false, _) => Suite::Unrun { why: crate::queue::runs::NO_SUITE.to_owned() },
        (true, Some(0)) => Suite::Ran { passed: true, failures: Vec::new(), tail: Vec::new(), tests: r.tests },
        (true, _) => Suite::Ran { passed: false, failures: r.failures.clone(), tail: r.tail.clone(), tests: r.tests },
    }
}

// A run without a result: the sections it owed couldn't run, for `why`.
fn unrun(p: &mut Poster<'_>, (id, side, work): (&str, SideName, &ArenaWork), why: &str) {
    let suite = Some(Suite::Unrun { why: why.to_owned() });
    match work {
        ArenaWork::Walls { .. } => results(p, (id, side), None, suite),
        ArenaWork::RunClone { .. } | ArenaWork::Run { .. } => {
            results(p, (id, side), Some(Checks::Unrun { why: why.to_owned() }), suite);
        }
        ArenaWork::Clone | ArenaWork::Install | ArenaWork::Capture { .. } => {}
    }
}

// The side's checks, then its suite, as `Step::Checked` and `Step::Tested` put them.
fn results(p: &mut Poster<'_>, (id, side): (&str, SideName), checks: Option<Checks>, suite: Option<Suite>) {
    if let Some(checks) = checks {
        let row = match &checks {
            Checks::Ran { passed, .. } => row(id, side, Ok(*passed)),
            Checks::Unrun { why } => row(id, side, Err(why)),
        };
        if seats::stepped(p, &Step::Checked { id: id.to_owned(), side, checks }) {
            p.journal("arena.checked", None, row);
        }
    }
    if let Some(suite) = suite {
        let row = match &suite {
            Suite::Ran { passed, .. } => row(id, side, Ok(*passed)),
            Suite::Unrun { why } => row(id, side, Err(why)),
        };
        if seats::stepped(p, &Step::Tested { id: id.to_owned(), side, suite }) {
            p.journal("arena.tested", None, row);
        }
    }
}

// A result's journal row: whether it passed, or why it couldn't run.
fn row(id: &str, side: SideName, passed: Result<bool, &str>) -> Value {
    match passed {
        Ok(passed) => json!({"match": id, "side": side, "passed": passed}),
        Err(why) => json!({"match": id, "side": side, "why": why}),
    }
}

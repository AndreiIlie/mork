// An Arena side's jobs (fac-836): its clone goes on to the project's install, which lifts its turn's wait, and the
// capture of its committed head is its submission. A failed clone or install ends the side with nothing committed.

use mork_types::arena::{End, SideName, Submission};
use mork_types::state::{Job, Settlement};
use mork_types::work::{ArenaWork, Purpose};
use serde_json::json;

use super::seats;
use crate::decide::{Ctx, Decision, JobEnd};
use crate::post::Poster;
use crate::state::{Change, State};

/// An Arena side's job ended: settled once, with what follows for its side.
pub(crate) fn ended(state: &State, job: &Job, end: &JobEnd, ctx: Ctx<'_>) -> Decision {
    let Some(Purpose::Arena { id, side, work }) = job.purpose.clone() else { return Decision::default() };
    let mut p = Poster::for_ctx(state, ctx);
    p.ending = Some(job.id.clone());
    let end = if job.stop_requested { &JobEnd::Stopped } else { end };
    let how = match end {
        JobEnd::Finished { reply: Ok(_), .. } => Settlement::Applied,
        JobEnd::Finished { reply: Err(words), .. } | JobEnd::Failed { words } => {
            Settlement::Failed { words: words.clone() }
        }
        JobEnd::Stopped => Settlement::Stopped,
        JobEnd::Cut { .. } => Settlement::Cut,
    };
    if matches!(work, ArenaWork::Run { .. } | ArenaWork::Walls { .. }) {
        super::runs::freed(&mut p, &id, side, ctx);
    }
    if seats::current(&p, &id).is_some_and(|m| seats::live(&m)) {
        followed(&mut p, (&id, side, &work), end, ctx);
    }
    p.journal("job.settled", None, json!({"job": job.id.as_str(), "how": how}));
    let mut d = Decision { changes: vec![crate::agents::ends::settle(job, how, ctx.now)], ..Decision::default() };
    p.finish(&mut d);
    d
}

fn followed(p: &mut Poster<'_>, (id, side, work): (&str, SideName, &ArenaWork), end: &JobEnd, ctx: Ctx<'_>) {
    if matches!(work, ArenaWork::RunClone { .. } | ArenaWork::Run { .. } | ArenaWork::Walls { .. }) {
        return super::runs::ended(p, (id, side, work), end, ctx);
    }
    if matches!(work, ArenaWork::Capture { .. }) && captured_again(p, (id, side, work), end, ctx) {
        return;
    }
    let words = match end {
        JobEnd::Finished { reply: Ok(v), .. } => {
            return match work {
                ArenaWork::Clone => install(p, id, side, ctx),
                ArenaWork::Install => {}
                ArenaWork::Capture { end } => match serde_json::from_value::<Submission>(v.clone()) {
                    Ok(s) => seats::submit(p, id, side, s, ctx),
                    Err(e) => uncaptured(p, id, side, *end, &format!("its result isn't valid: {e}"), ctx),
                },
                ArenaWork::RunClone { .. } | ArenaWork::Run { .. } | ArenaWork::Walls { .. } => {}
            };
        }
        JobEnd::Finished { reply: Err(words), .. } | JobEnd::Failed { words } => words.as_str(),
        JobEnd::Stopped => "it was stopped",
        JobEnd::Cut { .. } => "it was cut",
    };
    match work {
        ArenaWork::Clone | ArenaWork::Install => seats::unmade(p, id, side, words, ctx),
        ArenaWork::Capture { end } => uncaptured(p, id, side, *end, words, ctx),
        ArenaWork::RunClone { .. } | ArenaWork::Run { .. } | ArenaWork::Walls { .. } => {}
    }
}

// A cut capture runs once more, as a cut run does: its committed head is still in its clone. The side's mark is kept
// only while it runs again, so a second cut in a row counts as nothing captured.
fn captured_again(
    p: &mut Poster<'_>,
    (id, side, work): (&str, SideName, &ArenaWork),
    end: &JobEnd,
    ctx: Ctx<'_>,
) -> bool {
    let Some(mut m) = seats::current(p, id) else { return false };
    let again = matches!(end, JobEnd::Cut { .. }) && !m.side(side).cut;
    if m.side(side).cut != again {
        m.side_mut(side).cut = again;
        p.other.push(Change::PutMatch(Box::new(m)));
    }
    if again {
        crate::queue::leases::start_job(p, Purpose::Arena { id: id.to_owned(), side, work: work.clone() }, ctx);
    }
    again
}

// Its install, when its project has one; with none, its turn's wait ends with its clone.
fn install(p: &mut Poster<'_>, id: &str, side: SideName, ctx: Ctx<'_>) {
    let Some(m) = seats::current(p, id) else { return };
    if ctx.config.projects.get(&m.task.project).is_some_and(|c| c.install.is_some()) {
        let purpose = Purpose::Arena { id: id.to_owned(), side, work: ArenaWork::Install };
        crate::queue::leases::start_job(p, purpose, ctx);
    }
}

// A head that couldn't be captured counts as nothing committed, its cost unknown.
fn uncaptured(p: &mut Poster<'_>, id: &str, side: SideName, end: End, why: &str, ctx: Ctx<'_>) {
    let none =
        Submission { end, head: None, files: 0, added: 0, removed: 0, cost_micros: 0, cost_unknown: true, ms: 0 };
    seats::submit(p, id, side, none, ctx);
    p.journal("arena.uncaptured", None, json!({"match": id, "side": side, "why": why}));
}

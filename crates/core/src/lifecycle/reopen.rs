//! A full card's submission withdrawn for its return to brief (fac-638), until its final landing starts, and its build
//! continued once the new plan is approved.

use mork_types::CardId;
use mork_types::action::{Action, ActionStatus, ActionWhat};
use mork_types::ask::AskKind;
use mork_types::card::{Card, Gates, Rebrief, Stage};
use mork_types::landing::Landing;
use mork_types::state::Job;
use serde_json::json;

use crate::decide::Ctx;
use crate::messages::asks;
use crate::post::Poster;
use crate::state::State;

// Once a base move is started, held or tried, or a PR's merge asked, the call may already have landed it. A local move
// still waiting to start (its turns running) isn't dispatched: the withdrawal drops it with the rest of the landing.
pub(super) fn landing_started(state: &State, c: &Card) -> bool {
    let ours = |card: &CardId| *card == c.id;
    let dispatched = |a: &Action| {
        let tried = matches!(a.status, ActionStatus::Started | ActionStatus::Held)
            || (a.status == ActionStatus::Pending && a.attempts > 0);
        let live = !matches!(a.status, ActionStatus::Done | ActionStatus::Dropped);
        matches!(&a.what, ActionWhat::MoveBase { card, .. } if ours(card) && tried)
            || matches!(&a.what, ActionWhat::Merge { card, .. } if ours(card) && live)
    };
    let pr_merge = matches!(c.landing, Some(Landing::Merge { .. })) && c.pr.is_some();
    let final_step = matches!(c.landing, Some(Landing::HandMerged));
    final_step || pr_merge || state.actions.values().any(dispatched)
}

/// Every gate of the head goes and the card is back at brief: a bundle, take, check, review, verification
/// or queue still running for it counts for nothing, and its review's waiting report and findings are never sent.
pub(super) fn withdraw(p: &mut Poster<'_>, mut c: Card, ctx: Ctx<'_>) -> Card {
    let (id, project) = (c.id.clone(), c.project.clone());
    let queued = c.landing.is_some();
    // A failed round's report held for the suite or waiting in triage goes with the submission, never sent.
    let held = crate::queue::order::candidate(&c).is_some_and(|k| k.round.is_some()) || c.triage.is_some();
    crate::reviews::triage::withdraw(p, &mut c);
    crate::queue::members::drop_landing(p, &mut c);
    c.gates = Gates { clean: c.gates.clean, ..Gates::default() };
    c.draft = None;
    // The decisions recorded after the withdrawal are numbered above the notes the card has now.
    let notes = notes_of(p.state, &c).len();
    marked(&mut c, notes);
    p.put_card(c.clone());
    super::retired::retire(p, &id, ctx);
    asks::close(p, id.as_str(), &[AskKind::ApprovePr, AskKind::Checks, AskKind::ApproveBrief]);
    let why = format!("{id} went back to brief");
    crate::reviews::end::withdrawn(p, &c, held, &why);
    if queued {
        let text = format!(
            "{id} left the merge queue: {why}. Once its build is submitted again and its gates pass, it is verified again and enters the queue at its back."
        );
        crate::queue::members::say(p, &id, "left the merge queue: it went back to brief", &text);
        p.journal("merge.left", Some(id.as_str()), json!({"why": "brief"}));
        crate::queue::train::maintain(p, project.as_str(), ctx);
    }
    p.card(&id).unwrap_or(c)
}

// The card back at brief, its fix request held for the withdrawn submission dropped (fac-638).
fn marked(c: &mut Card, notes: usize) {
    let mut previous = c.brief.take().unwrap_or_default();
    if let Some(plan) = c.plan.take() {
        previous.push_str(&plan.approved_words());
    }
    c.previous_plan = Some(previous);
    c.approval = None;
    c.sketch = None;
    c.risks.clear();
    c.stage = Stage::Brief;
    c.recap = false;
    c.fix_import = None;
    c.rebrief = Some(Rebrief { notes, asked: None, continued: None });
}

/// The new plan was approved: asks the builder to continue the build, naming the decisions recorded since the return
/// to brief, and binds the next submission to that request.
pub(super) fn continued(p: &mut Poster<'_>, mut c: Card, from: usize) {
    let id = c.id.clone();
    let all = notes_of(p.state, &c);
    let total = all.len();
    let gone = mork_types::decisions::withdrawn(&all);
    let since: Vec<String> = all
        .iter()
        .zip(gone)
        .enumerate()
        .filter(|(i, (n, g))| {
            !g && mork_types::decisions::number(total, *i) > from && mork_types::decisions::decision_words(n).is_some()
        })
        .map(|(_, (n, _))| n.clone())
        .collect();
    let decisions = if since.is_empty() {
        "No decision was recorded on the card since it went back to brief.".to_owned()
    } else {
        format!("The decisions recorded since it went back to brief, newest first:\n\n{}", since.join("\n\n"))
    };
    let approved = c.plan.as_ref().and_then(|plan| plan.deliverable()?.approved.as_ref());
    let plan = approved.map(|a| format!("\n\nThe new plan:\n\n{}", a.text)).unwrap_or_default();
    let before_built = if super::submission::rolls_over(&c) {
        "Before answering `built`, commit your changes and run the checks and the tests of what they touched."
    } else {
        "Before a `built` that submits the card, merge the base's tip, already in the clone as `origin/<base>` and kept current by the engine (the clone has no remote: don't fetch), into the branch, commit, and run the checks and the tests of what it touched."
    };
    let text = format!(
        "{id}'s new plan is approved. Continue the build to it, given whole below, and the decisions recorded on its card: what the old plan built and the new one keeps stays, the rest is changed to it.{plan}\n\n{decisions}\n\n\
         Its earlier submission was withdrawn: from a turn that read this request, {}. {before_built}",
        super::brief::finish_words(&c)
    );
    let seq = crate::messages::requests::ask_continue(p, &id, &text);
    c.rebrief.iter_mut().for_each(|r| r.continued = Some(seq));
    p.put_card(c);
    p.journal("brief.continued", Some(id.as_str()), json!({"seq": seq, "decisions": since.len()}));
}

fn notes_of(state: &State, c: &Card) -> Vec<String> {
    let board = state.board.get(&c.id);
    let description = board.map_or(&c.description, |b| &b.description);
    crate::board::notes::apart(state, board, description).0
}

/// Whether this turn may submit the build: after a new plan (fac-638), only one whose news reached the request to
/// continue it. One begun before submits nothing.
pub fn read_continuation(card: &Card, job: &Job) -> bool {
    card.rebrief.and_then(|r| r.continued).is_none_or(|seq| job.seen.is_some_and(|seen| seq < seen))
}

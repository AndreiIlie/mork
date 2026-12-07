//! A plat card (fac-945): its builder drafts each deliverable's plat plan at brief, a walled job checks the draft before
//! its recap reaches the approve ask, and the approve stamps the draft as offered before the build turn starts.

use mork_types::ask::AskKind;
use mork_types::card::{Card, Stage};
use mork_types::config::Config;
use mork_types::reply::Role;
use mork_types::work::Purpose;
use mork_types::{CardId, JobId};
use serde_json::json;

use crate::decide::{Ctx, Intent};
use crate::messages::asks;
use crate::post::Poster;
use crate::state::State;

// The headline of the request to fix a draft its check found problems in.
const PROBLEMS: &str = "plat check found problems in your draft";

// The card's current deliverable, numbered from 1 as plat numbers a plan's deliverables.
fn current(c: &Card) -> usize {
    c.plan.as_ref().map_or(1, |p| p.current + 1)
}

/// A plat card's recap is held for the check of its draft, which offers it; an earlier recap's offer is withdrawn.
pub(super) fn recapped(p: &mut Poster<'_>, c: &Card) {
    asks::close(p, c.id.as_str(), &[AskKind::ApproveBrief]);
    p.intent(Intent::StartJob { purpose: Purpose::PlatCheck { card: c.id.clone(), deliverable: current(c) } });
}

/// The check of the draft ended with plat's problems in it: none offers the recap it checked, any withdraws it and asks
/// the builder to write or fix the draft. A recap withdrawn or recapped again since is left to its own check.
pub(crate) fn checked(
    p: &mut Poster<'_>,
    mut c: Card,
    purpose: &Purpose,
    job: &JobId,
    problems: &[String],
    ctx: Ctx<'_>,
) {
    if !stands(p, &c, purpose, job) {
        return;
    }
    if problems.is_empty() {
        let seq = c.recaps.last().copied();
        super::brief::offer(p, &mut c, ctx, seq);
        p.put_card(c);
        return;
    }
    let id = c.id.clone();
    if super::brief::redraft(p, &mut c) {
        p.put_card(c);
    }
    let list: String = problems.iter().map(|x| format!("\n- {x}")).collect();
    let text = format!(
        "{PROBLEMS} at `$MORK_PLAT_DRAFT`, so your recap isn't offered for approval:\n{list}\n\nWrite or fix the draft, \
         check it with `plat check --draft \"$MORK_PLAT_DRAFT\"`, then recap again."
    );
    crate::messages::requests::ask_agent(p, &id, Role::Builder, PROBLEMS, &text);
}

// Its recap still waits at the deliverable it checked, and no later recap's check is owed or running.
fn stands(p: &Poster<'_>, c: &Card, purpose: &Purpose, job: &JobId) -> bool {
    let Purpose::PlatCheck { deliverable, .. } = purpose else { return false };
    let later = p.state.owed_work.contains_key(&purpose.key())
        || p.state.jobs.values().any(|j| j.id != *job && j.settled.is_none() && j.purpose.as_ref() == Some(purpose));
    c.stage == Stage::Brief && c.draft.is_some() && !c.recap && current(c) == *deliverable && !later
}

/// A plat card's approve owes the stamp of its offered draft, in the decision that asks for the build.
pub(super) fn approved(p: &mut Poster<'_>, c: &Card) {
    if c.plat {
        p.intent(Intent::StartJob { purpose: Purpose::PlatApprove { card: c.id.clone(), deliverable: current(c) } });
    }
}

/// The stamp is made: the builder's build turn goes on.
pub(crate) fn stamped(p: &mut Poster<'_>, card: &CardId, purpose: &Purpose) {
    if let Purpose::PlatApprove { deliverable, .. } = purpose {
        p.journal("plat.approved", Some(card.as_str()), json!({"deliverable": deliverable}));
    }
}

/// Whether `/resume` runs a failed stamp again: only for the plan its card's approve approved, never back at brief.
pub(crate) fn restamps(c: &Card) -> bool {
    c.stage != Stage::Brief
}

fn stamping(w: &Purpose, card: &CardId) -> bool {
    matches!(w, Purpose::PlatApprove { card: id, .. } if id == card)
}

// Where the card's stamped plan is: the clone's, or its project's plat store's.
fn stamped_plan(c: &Card, config: &Config) -> String {
    match config.projects.get(&c.project).and_then(|p| p.plat_store.as_deref()) {
        Some(store) => format!("`{store}/plans/{}.json`", c.id),
        None => format!("the clone's `.plat/plans/{}.json`", c.id),
    }
}

/// The plat card's sentence of each request to plan a deliverable at brief; none on any other card.
pub(super) fn brief_words(c: &Card, config: &Config) -> String {
    if !c.plat {
        return String::new();
    }
    format!(
        " This is a plat card: write this deliverable's plat plan at `$MORK_PLAT_DRAFT` (a later deliverable copies the \
         stamped plan from {} and appends its own), one plat deliverable for each of the card's deliverables, and check \
         it with `plat check --draft \"$MORK_PLAT_DRAFT\"`; your recap reaches approval only once plat's check accepts it.",
        stamped_plan(c, config)
    )
}

/// The build request's sentence on an in-repo plat map: the stamped plan is committed as it is.
pub(super) fn build_words(c: &Card, config: &Config) -> String {
    let store = config.projects.get(&c.project).and_then(|p| p.plat_store.as_ref());
    if !c.plat || store.is_some() {
        return String::new();
    }
    format!("Commit `.plat/plans/{}.json` exactly as the approve stamped it. ", c.id)
}

/// Whether the card's builder waits on the stamp of its approved plan: owed, running, or failed until `/resume`.
pub(crate) fn holds(state: &State, card: &CardId) -> bool {
    state.owed_work.values().any(|w| stamping(w, card))
        || state.jobs.values().any(|j| j.settled.is_none() && j.purpose.as_ref().is_some_and(|w| stamping(w, card)))
        || state.cards.get(card).is_some_and(|c| c.failed_job.as_ref().is_some_and(|w| stamping(w, card)))
}

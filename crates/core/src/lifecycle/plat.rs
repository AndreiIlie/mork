//! A plat card (fac-945): its builder's draft of each deliverable's plat plan is checked before its approve ask and
//! stamped at approve, and each built head passes plat verify before its deliverable rolls over or its checks start.

use mork_types::ask::AskKind;
use mork_types::card::{Card, PendingRollover, Stage};
use mork_types::config::Config;
use mork_types::reply::Role;
use mork_types::work::Purpose;
use mork_types::{CardId, JobId, Sha};
use serde_json::json;

use crate::decide::{Ctx, Intent};
use crate::messages::asks;
use crate::post::Poster;
use crate::state::State;

// The headline of the request to fix a draft its check found problems in.
const PROBLEMS: &str = "plat check found problems in your draft";
// The headline of the request to fix a built head plat verify found hard findings in.
const FINDINGS: &str = "Fix plat verify's hard findings";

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

/// Whether the card's builder waits on the stamp of its approved plan (owed, running, or failed until `/resume`), or on
/// plat verify of its head (owed or running), which a turn could race into the rollover's fresh session.
pub(crate) fn holds(state: &State, card: &CardId) -> bool {
    let held = |w: &Purpose| stamping(w, card) || verifying(w, card);
    state.owed_work.values().any(held)
        || state.jobs.values().any(|j| j.settled.is_none() && j.purpose.as_ref().is_some_and(held))
        || state.cards.get(card).is_some_and(|c| c.failed_job.as_ref().is_some_and(|w| stamping(w, card)))
}

fn verifying(w: &Purpose, card: &CardId) -> bool {
    matches!(w, Purpose::PlatVerify { card: id, .. } if id == card)
}

/// Starts plat verify of a plat card's head that hasn't passed it, each finished deliverable's verified head and the
/// head pinned as their end commits: true while it runs, the card left for the caller to put.
pub(super) fn verify_first(p: &mut Poster<'_>, c: &mut Card, ctx: Ctx<'_>) -> bool {
    let Some(head) = c.head.clone().filter(|h| c.plat && c.gates.plat_verified.as_ref() != Some(h)) else {
        return false;
    };
    let finished = c.plan.as_ref().and_then(|p| p.deliverables.get(..p.current)).unwrap_or_default();
    let mut ends: Vec<Sha> = finished.iter().filter_map(|d| d.approved.as_ref()?.verified.clone()).collect();
    ends.push(head.clone());
    c.gates.plat_verifying = Some(head);
    crate::queue::leases::start_job(p, Purpose::PlatVerify { card: c.id.clone(), ends }, ctx);
    true
}

/// A finished deliverable rolls over once its head passes plat verify; on a card of no plat map, at once.
pub(super) fn rollover(p: &mut Poster<'_>, mut c: Card, next: PendingRollover, ctx: Ctx<'_>) {
    if verify_first(p, &mut c, ctx) {
        c.gates.rollover = Some(next);
        p.put_card(c);
    } else {
        super::handoff::rollover(p, c, next, ctx);
    }
}

/// plat verify ended with its hard findings: none rolls the deliverable over or starts the head's checks, any goes back
/// to the builder. One of a head the card moved off, or whose submission was withdrawn, counts for nothing.
pub(crate) fn verified(p: &mut Poster<'_>, mut c: Card, purpose: &Purpose, findings: &[String], ctx: Ctx<'_>) {
    let Purpose::PlatVerify { ends, .. } = purpose else { return };
    let head = ends.last();
    if head.is_none() || c.gates.plat_verifying.as_ref() != head || c.head.as_ref() != head {
        return;
    }
    c.gates.plat_verifying = None;
    let rollover = c.gates.rollover.take();
    if findings.is_empty() {
        c.gates.plat_verified = head.cloned();
        return match rollover {
            Some(next) => super::handoff::rollover(p, c, next, ctx),
            None => super::gates::start_checks(p, c, ctx),
        };
    }
    let list: Vec<String> = findings.iter().enumerate().map(|(i, f)| format!("{}. {f}", i + 1)).collect();
    let text = format!(
        "{FINDINGS} below ({})\n\n{}\n\nFix the code, commit, then answer `built` again.",
        findings.len(),
        list.join("\n")
    );
    // A rollover's fix stays in the session that built its deliverable: a fix round would start a fresh one.
    if rollover.is_some() {
        let id = c.id.clone();
        p.put_card(c);
        crate::messages::requests::ask_agent(p, &id, Role::Builder, FINDINGS, &text);
    } else {
        super::fixes::send_back(p, c, &text);
    }
}

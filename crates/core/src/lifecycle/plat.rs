//! A plat card (fac-945): each draft is checked before its approve ask and stamped at approve, each built head passes
//! plat verify, and its plan is applied in its candidate (an in-repo map) or once it landed (a plat store).

use std::borrow::Cow;

use mork_types::ask::AskKind;
use mork_types::card::{Card, PendingRollover, Stage};
use mork_types::config::{Config, ProjectConfig};
use mork_types::reply::Role;
use mork_types::review::Contents;
use mork_types::work::Purpose;
use mork_types::{CardId, JobId, Sha};
use serde_json::{Value, json};

use crate::decide::{Ctx, Intent, JobEnd};
use crate::messages::asks;
use crate::post::Poster;
use crate::state::State;

// The headline of the request to fix a draft its check found problems in.
const PROBLEMS: &str = "plat check found problems in your draft";
// The headline of the request to fix a built head plat verify found hard findings in.
pub(super) const FINDINGS: &str = "Fix plat verify's hard findings";

// The card's current deliverable, numbered from 1 as plat numbers a plan's deliverables.
pub(super) fn current(c: &Card) -> usize {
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
         it with `plat check --draft \"$MORK_PLAT_DRAFT\"`; your recap reaches approval only once plat's check accepts it. \
         A deliverable's `changes` lists only the boxes whose map entry changes: a box added or removed, or its owned \
         paths, code items (imports, routes, tables, symbols), rules or flows. Editing a file needs no box in the plan, \
         and a deliverable that changes no box carries `\"changes\": []`; `plat verify` still checks every built head \
         against the plan, so an unplanned map change is still caught.",
        stamped_plan(c, config)
    )
}

/// The build request's sentence on an in-repo plat map: the stamped plan is committed as it is.
pub(super) fn build_words(c: &Card, config: &Config) -> String {
    if !in_repo(c, config.projects.get(&c.project)) {
        return String::new();
    }
    format!("Commit `.plat/plans/{}.json` exactly as the approve stamped it. ", c.id)
}

/// Whether the card's builder waits on the stamp of its approved plan (owed, running, or failed until `/resume`), or on
/// plat verify of its head (owed or running), which a turn could race into the rollover's fresh session.
pub(crate) fn holds(state: &State, card: &CardId) -> bool {
    let held = |w: &Purpose| verifying(w, card) || super::plat_mismatch::amending(w, card);
    stamp_pending(state, card)
        || state.owed_work.values().any(held)
        || state.jobs.values().any(|j| j.settled.is_none() && j.purpose.as_ref().is_some_and(held))
}

/// Whether the stamp of the card's approved plan is owed, running, or failed until `/resume`: its stamped plan isn't
/// written yet.
pub fn stamp_pending(state: &State, card: &CardId) -> bool {
    let held = |w: &Purpose| stamping(w, card);
    state.owed_work.values().any(held)
        || state.jobs.values().any(|j| j.settled.is_none() && j.purpose.as_ref().is_some_and(held))
        || state.cards.get(card).is_some_and(|c| c.failed_job.as_ref().is_some_and(held))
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
    super::plat_mismatch::withdraw(p, c);
    let ends = ends(c, &head);
    c.gates.plat_verifying = Some(head);
    crate::queue::leases::start_job(p, Purpose::PlatVerify { card: c.id.clone(), ends }, ctx);
    true
}

/// Each of a plat card's deliverables' end commits for plat, in order: the finished ones' verified heads, then `head`.
pub fn ends(c: &Card, head: &Sha) -> Vec<Sha> {
    let mut ends = finished_ends(c);
    ends.push(head.clone());
    ends
}

/// The end commits a plat card's map pins its stamped plan to: the finished deliverables' verified heads, then its head
/// only once that passed plat verify or while its mismatches are held, so the map shows them.
pub fn shown_ends(c: &Card) -> Vec<Sha> {
    let mut ends = finished_ends(c);
    let held = |h: &Sha| c.gates.plat_mismatch.as_ref().is_some_and(|m| &m.head == h);
    ends.extend(c.head.clone().filter(|h| c.gates.plat_verified.as_ref() == Some(h) || held(h)));
    ends
}

fn finished_ends(c: &Card) -> Vec<Sha> {
    let finished = c.plan.as_ref().and_then(|p| p.deliverables.get(..p.current)).unwrap_or_default();
    finished.iter().filter_map(|d| d.approved.as_ref()?.verified.clone()).collect()
}

/// Whether a card's plat map is in its repository, its project's config given: its candidates apply its plan and carry
/// the map's update.
pub fn in_repo(c: &Card, project: Option<&ProjectConfig>) -> bool {
    c.plat && project.is_some_and(|p| p.plat_store.is_none())
}

/// The map an in-repo plat card's candidate updates.
pub const MAP: &str = ".plat/map.json";

/// `contents` as the review gate compares it: an in-repo plat card's map left out, Mork's fold of its approved plan,
/// which changes whenever another plat card lands first.
pub(crate) fn gated<'a>(c: &Card, contents: &'a Contents, config: &Config) -> Cow<'a, Contents> {
    if !in_repo(c, config.projects.get(&c.project)) || !contents.contains_key(MAP) {
        return Cow::Borrowed(contents);
    }
    let mut out = contents.clone();
    out.remove(MAP);
    Cow::Owned(out)
}

pub(super) fn numbered(lines: &[String]) -> String {
    lines.iter().enumerate().map(|(i, l)| format!("{}. {l}", i + 1)).collect::<Vec<_>>().join("\n")
}

/// plat apply refused the card's plan on its candidate: the card returns to its builder with plat's blocking lines.
pub(crate) fn refused(p: &mut Poster<'_>, c: Card, purpose: &Purpose, lines: &[String], ctx: Ctx<'_>) {
    let (head, on) =
        if let Purpose::Candidate { head, on, .. } = purpose { (head.short(), on.short()) } else { ("?", "?") };
    let text = format!(
        "plat apply refused {}'s plan on its candidate (its head {head} merged onto {on}), below ({}):\n\n{}\n\nFix \
         the code; a finding the code can't answer, such as the map's drift under the plan's boxes, needs the plan \
         agreed again through `brief`.",
        c.id,
        lines.len(),
        numbered(lines)
    );
    crate::queue::members::leave(p, c, "plat apply refused its plan on its candidate", &text, ctx);
}

/// A landed card's clone goes; on an external plat store, only once plat apply has run in it, folding its plan into the
/// store's map.
pub(crate) fn landed(p: &mut Poster<'_>, c: &Card, keep: bool, ctx: Ctx<'_>) {
    let store = ctx.config.projects.get(&c.project).is_some_and(|x| x.plat_store.is_some());
    match c.head.as_ref().filter(|_| c.plat && store) {
        Some(head) => {
            let purpose = Purpose::PlatApply { card: c.id.clone(), ends: ends(c, head), keep };
            crate::queue::leases::start_job(p, purpose, ctx);
        }
        None => crate::queue::landing::clone_goes(p, &c.id, c.run, keep),
    }
}

/// plat apply after landing ended: applied, it is journaled; else the operator is told, a refusal having left the map
/// and plan as they were and any other end maybe not, as a landed card raises no ask. Either way its clone goes.
pub(crate) fn applied(p: &mut Poster<'_>, card: Option<Card>, purpose: &Purpose, end: &JobEnd, ctx: Ctx<'_>) {
    let Purpose::PlatApply { card: id, keep, .. } = purpose else { return };
    let project = card.as_ref().and_then(|c| ctx.config.projects.get(&c.project));
    let store = project.and_then(|x| x.plat_store.as_deref()).unwrap_or("the plat store");
    let kept = format!(
        "The map is unchanged and its plan stays at `{store}/plans/{id}.json`. Apply it by hand once the map is put \
         right"
    );
    let partway = format!(
        "plat apply may have stopped partway: check `{store}/map.json` and `{store}/plans/{id}.json` before applying \
         the plan by hand"
    );
    let failure = match end {
        JobEnd::Finished { reply: Ok(v), .. } if v["applied"].as_bool() == Some(true) => None,
        JobEnd::Finished { reply: Ok(v), .. } => Some((refusal(v), kept)),
        JobEnd::Failed { words } | JobEnd::Finished { reply: Err(words), .. } => {
            Some((format!("plat apply couldn't run: {}", words.trim()), partway))
        }
        JobEnd::Cut { .. } => Some(("plat apply was interrupted".to_owned(), partway)),
        JobEnd::Stopped => Some(("plat apply was stopped".to_owned(), partway)),
    };
    match failure {
        None => p.journal("plat.applied", Some(id.as_str()), json!({})),
        Some((why, then)) => {
            let text = format!(
                "{id} landed, but {why}\n\n{then}, approving it again first: its approvals went with the card."
            );
            crate::reviews::cards::to_operator(p, id, &text);
        }
    }
    if let Some(c) = card {
        crate::queue::landing::clone_goes(p, id, c.run, *keep);
    }
}

fn refusal(v: &Value) -> String {
    match serde_json::from_value::<Vec<String>>(v["findings"].clone()) {
        Ok(lines) => {
            format!("plat apply refused its plan on the plat store ({}):\n\n{}", lines.len(), numbered(&lines))
        }
        Err(e) => format!("plat apply's result isn't valid: {e}"),
    }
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
/// to the builder, or with delegation off waits on the operator's ask. One of a head the card moved off, or whose submission was withdrawn, counts for nothing.
pub(crate) fn verified(p: &mut Poster<'_>, mut c: Card, purpose: &Purpose, findings: &[String], ctx: Ctx<'_>) {
    let Purpose::PlatVerify { ends, .. } = purpose else { return };
    let Some(head) = ends.last() else { return };
    if c.gates.plat_verifying.as_ref() != Some(head) || c.head.as_ref() != Some(head) {
        return;
    }
    c.gates.plat_verifying = None;
    if findings.is_empty() {
        c.gates.plat_verified = Some(head.clone());
        return match c.gates.rollover.take() {
            Some(next) => super::handoff::rollover(p, c, next, ctx),
            None => super::gates::start_checks(p, c, ctx),
        };
    }
    // With delegation off they wait on the operator's Fix code or Accept & amend map (fac-946).
    if c.delegated {
        send_back(p, c, FINDINGS, &fix_text(findings));
    } else {
        super::plat_mismatch::hold(p, c, head, findings);
    }
}

/// The fix request of a built head's hard findings.
pub(super) fn fix_text(findings: &[String]) -> String {
    format!(
        "{FINDINGS} below ({})\n\n{}\n\nFix the code, commit, then answer `built` again.",
        findings.len(),
        numbered(findings)
    )
}

/// A request about its built head goes back to the builder: a plain one before a rollover, else a fix round.
pub(super) fn send_back(p: &mut Poster<'_>, mut c: Card, headline: &str, text: &str) {
    // A rollover's fix stays in the session that built its deliverable: a fix round would start a fresh one.
    if c.gates.rollover.take().is_some() {
        let id = c.id.clone();
        p.put_card(c);
        crate::messages::requests::ask_agent(p, &id, Role::Builder, headline, text);
    } else {
        super::fixes::send_back(p, c, text);
    }
}

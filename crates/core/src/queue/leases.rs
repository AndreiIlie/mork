use std::collections::BTreeMap;

use mork_types::lease::{Lease, LeaseKind};
use mork_types::work::Purpose;
use mork_types::{AgentKey, CardId};
use serde_json::json;

use crate::decide::{Ctx, Decision, Intent};
use crate::post::Poster;
use crate::state::{Change, State};

/// The holder of the engine's own leases.
pub const ENGINE: &str = "engine";

pub(crate) fn live(p: &Poster<'_>) -> BTreeMap<mork_types::LeaseId, Lease> {
    let mut all = p.state.leases.clone();
    for c in &p.other {
        if let Change::PutLease(l) = c {
            all.insert(l.id.clone(), l.clone());
        }
        if let Change::RemoveLease { id } = c {
            all.remove(id);
        }
    }
    all
}

fn grant(p: &mut Poster<'_>, l: Lease) {
    p.journal(
        "lease.granted",
        l.card.as_ref().map(CardId::as_str),
        json!({"lease": l.id, "holder": l.holder.as_str(), "kind": l.kind}),
    );
    p.other.push(Change::PutLease(l));
}

pub fn started(state: &State) -> Decision {
    let mut d = Decision::default();
    // The jobs owed before the stop and never recorded run now (M3.9), a clone's imports one at a
    // time (`joins::recover`, fac-97).
    for purpose in state.owed_work.values().filter(|w| !super::joins::is_import(w)) {
        d.intents.push(crate::decide::Intent::StartJob { purpose: purpose.clone() });
    }
    d
}

fn engine_lease(card: &CardId) -> mork_types::LeaseId {
    mork_types::LeaseId::new(format!("{ENGINE}-{card}"))
}

/// Starts a job of no agent's turn; the engine's test runs wait for a slot first (4.9.7).
pub fn start_job(p: &mut Poster<'_>, mut purpose: Purpose, ctx: Ctx<'_>) {
    let (card, kind) = match &purpose {
        // A clone's imports run one at a time (fac-97).
        Purpose::Bundle { card, base_in: Some(_), recover, .. } => {
            super::joins::start(p, card, true, recover.clone());
            return;
        }
        Purpose::Suite { .. }
        | Purpose::JoinTest { .. }
        | Purpose::Incorporate { .. }
        | Purpose::Final { .. }
        | Purpose::Sandbox { .. }
        | Purpose::Snapshot { .. } => return,
        Purpose::Check { card, .. } => (card.clone(), Some(LeaseKind::Checks)),
        // A PR's train checks take no slot, so its round starts while suites hold them (fac-356).
        Purpose::TrainRun { card, .. } if slotless_checks(p, &purpose) => (card.clone(), None),
        Purpose::TrainRun { card, .. } => (card.clone(), Some(LeaseKind::Suite)),
        Purpose::Clone { .. }
        | Purpose::Install { .. }
        | Purpose::Bundle { .. }
        | Purpose::SeatClone { .. }
        | Purpose::Opening { .. }
        | Purpose::Candidate { .. }
        | Purpose::Build { .. } => return p.intent(Intent::StartJob { purpose }),
    };
    let Some(mut c) = p.card(&card) else { return };
    if let Purpose::TrainRun { cargo_target, .. } = &mut purpose
        && cargo_target.is_some()
        && super::runs::outside_review(p.state, &c)
    {
        *cargo_target = None;
    }
    if cargo_busy(p, &purpose) || kind.is_some_and(|kind| !lease_job(p, &c, kind, ctx)) {
        if c.gates.slot_wait.as_ref() != Some(&purpose) {
            c.gates.slot_wait = Some(purpose);
            p.put_card(c);
        }
        return;
    }
    c.gates.slot_wait = None;
    p.put_card(c);
    p.intent(Intent::StartJob { purpose });
}

fn lease_job(p: &mut Poster<'_>, c: &mork_types::card::Card, kind: LeaseKind, ctx: Ctx<'_>) -> bool {
    let id = engine_lease(&c.id);
    let all = live(p);
    // A replacement may reuse its card's lease once the previous run stops using it.
    if all.contains_key(&id) {
        return !running(p, |w| runs_of(p, w, &c.id));
    }
    let slots = ctx.config.projects.get(&c.project).map_or(1, |project| project.slots);
    let taken = all.values().filter(|l| l.project == c.project).count();
    if taken as u64 >= slots || all.len() as u64 >= ctx.config.mork.max_test_runs {
        return false;
    }
    grant(
        p,
        Lease {
            id,
            project: c.project.clone(),
            card: Some(c.id.clone()),
            holder: AgentKey::new(ENGINE),
            kind,
            reclaim_by: None,
        },
    );
    true
}

// Engine runs waiting for a slot get one, in no promised order.
pub(crate) fn start_waiting(p: &mut Poster<'_>, ctx: Ctx<'_>) {
    let waiting: Vec<(CardId, Purpose)> = p
        .state
        .cards
        .keys()
        .filter_map(|id| p.card(id))
        .filter(|c| c.stage.is_live() && !c.paused)
        .filter_map(|c| c.gates.slot_wait.clone().map(|w| (c.id.clone(), w)))
        .collect();
    for (id, purpose) in waiting {
        // A project with no checks takes no slot: its checks pass at once, as `start_checks` has them.
        if let (Purpose::Check { .. }, Some(mut c)) = (&purpose, p.card(&id))
            && !crate::lifecycle::gates::has_checks(&c, ctx)
        {
            c.gates.slot_wait = None;
            crate::lifecycle::gates::start_checks(p, c, ctx);
            continue;
        }
        super::runs::start_owed(p, purpose, ctx);
    }
}

fn running(p: &Poster<'_>, of: impl Fn(&Purpose) -> bool) -> bool {
    p.state
        .jobs
        .values()
        .any(|j| j.settled.is_none() && p.ending.as_ref() != Some(&j.id) && j.purpose.as_ref().is_some_and(&of))
}

fn owed(p: &Poster<'_>, of: impl Fn(&Purpose) -> bool) -> bool {
    p.state
        .owed_work
        .iter()
        .any(|(key, w)| of(w) && !p.other.iter().any(|c| matches!(c, Change::RemoveOwedWork { key: k } if k == key)))
        || p.intents.iter().any(|i| matches!(i, Intent::StartJob { purpose } if of(purpose)))
}

fn cargo_busy(p: &Poster<'_>, purpose: &Purpose) -> bool {
    let Purpose::TrainRun { cargo_target: Some(project), .. } = purpose else { return false };
    let uses = |w: &Purpose| matches!(w, Purpose::TrainRun { cargo_target: Some(other), .. } if other == project);
    running(p, uses) || owed(p, uses)
}

fn slotless_checks(p: &Poster<'_>, w: &Purpose) -> bool {
    matches!(
        w,
        Purpose::TrainRun { card, checks: true, test: None, .. } if p.card_ref(card).is_some_and(super::runs::pr_entry)
    )
}

fn runs_of(p: &Poster<'_>, w: &Purpose, card: &CardId) -> bool {
    !slotless_checks(p, w)
        && matches!(w, Purpose::Check { card: c, .. } | Purpose::TrainRun { card: c, .. } if c == card)
}

pub(crate) fn release_job_lease(p: &mut Poster<'_>, card: &CardId) -> bool {
    let id = engine_lease(card);
    let of_card = |w: &Purpose| runs_of(p, w, card);
    if !live(p).contains_key(&id) || running(p, of_card) || owed(p, of_card) {
        return false;
    }
    p.journal("lease.done", Some(card.as_str()), json!({"lease": id}));
    p.other.push(Change::RemoveLease { id });
    true
}

/// A recorded or owed job ended. Its slot and Cargo target can now go to waiting jobs.
pub fn job_done(p: &mut Poster<'_>, purpose: &Purpose, ctx: Ctx<'_>) {
    let (Purpose::Check { card, .. } | Purpose::TrainRun { card, .. }) = purpose else { return };
    let released = release_job_lease(p, card);
    if released || matches!(purpose, Purpose::TrainRun { cargo_target: Some(_), .. }) {
        start_waiting(p, ctx);
    }
}

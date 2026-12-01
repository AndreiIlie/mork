use mork_types::card::{Card, Mode, Stage};
use mork_types::command::Pick;
use mork_types::plan::Assignment;
use mork_types::reply::Role;
use mork_types::state::Sender;
use mork_types::work::Purpose;
use mork_types::{CardId, JobId, Sha};
use serde_json::json;

use crate::decide::{Ctx, Decision};
use crate::messages::{places, requests};
use crate::post::Poster;
use crate::state::State;

pub(super) fn complete(c: &Card) -> bool {
    c.assignment.is_none()
        && c.plan.as_ref().is_some_and(|p| {
            !p.deliverables.is_empty()
                && p.deliverables.iter().all(|d| d.approved.as_ref().is_some_and(|a| a.verified.is_some()))
        })
}

fn building(state: &State, id: &CardId) -> Result<Card, Decision> {
    let c = super::card(state, id.as_str())?;
    if c.mode != Mode::Full || c.stage != Stage::Build || super::mock::open(&c) || c.gates.built_pending {
        return Err(Decision::refused("a builder assignment needs an approved deliverable at build"));
    }
    Ok(c)
}

pub(super) fn assign(state: &State, from: &Sender, id: &CardId, pick: &Pick, task: &str, ctx: Ctx<'_>) -> Decision {
    let mut c = match building(state, id) {
        Ok(c) => c,
        Err(d) => return d,
    };
    let Some(mut plan) = c.plan.take() else { return Decision::refused("record an outline first") };
    let index = match super::plan::index_of(&plan, pick) {
        Ok(i) => i,
        Err(e) => return Decision::refused(e),
    };
    let d = &mut plan.deliverables[index];
    let Some(approved) = d.approved.as_mut().filter(|_| !task.trim().is_empty()) else {
        return Decision::refused("assign an approved deliverable with its build or fix task");
    };
    if c.assignment.as_ref().is_some_and(|a| a.deliverable != d.name) {
        return Decision::refused("finish the current builder's handoff first");
    }
    let Some(owner) = crate::agents::children::builders(state, &c)
        .find(|a| a.deliverable.as_ref() == Some(&d.name))
        .and_then(|a| places::who_of(state, &a.key))
    else {
        return Decision::refused("the deliverable has no builder");
    };
    let start = c.assignment.as_ref().and_then(|a| a.start.clone());
    let name = d.name.clone();
    let mut p = Poster::for_ctx(state, ctx);
    let request = crate::agents::children::task(&mut p, &owner, from, task.trim());
    approved.verified = None;
    plan.current = index;
    c.plan = Some(plan);
    c.assignment = Some(Assignment {
        request,
        builder: owner.key.clone(),
        deliverable: name.clone(),
        start,
        questions: Vec::new(),
        clarifications: Vec::new(),
        reported: None,
        captured: None,
    });
    p.put_card(c);
    let mut decision = Decision::ok(json!({"plan.assign": {"card": id, "builder": owner.key, "deliverable": name}}));
    p.finish(&mut decision);
    decision
}

pub(super) fn verify(state: &State, id: &CardId, head: &Sha, ctx: Ctx<'_>) -> Decision {
    let mut c = match building(state, id) {
        Ok(c) => c,
        Err(d) => return d,
    };
    let id = c.id.clone();
    let Some(assignment) = c.assignment.take().filter(|a| a.captured.as_ref() == Some(head)) else {
        return Decision::refused("verify the owner's successfully captured clean commit after its build report");
    };
    let Some(start) = assignment.start else {
        return Decision::refused("the assignment has no observed starting checkout commit");
    };
    if c.head.as_ref() != Some(head) || !c.gates.clean || crate::agents::checkout::capture_pending(state, &c.id) {
        return Decision::refused("the captured commit has changed");
    }
    let Some(plan) = c.plan.as_mut() else { return Decision::refused("missing outline") };
    let Some(approved) =
        plan.deliverables.iter_mut().find(|d| d.name == assignment.deliverable).and_then(|d| d.approved.as_mut())
    else {
        return Decision::refused("the captured deliverable's plan has been withdrawn");
    };
    approved.verified = Some(head.clone());
    let next = plan.deliverables.iter().position(|d| d.approved.as_ref().is_none_or(|a| a.verified.is_none()));
    let mut p = Poster::for_ctx(state, ctx);
    if let Some(i) = next.filter(|i| plan.deliverables[*i].approved.is_none()) {
        plan.current = i;
        let name = plan.deliverables[i].name.clone();
        c.stage = Stage::Brief;
        c.sketch = None;
        c.draft = None;
        super::baseline::planning(&mut p, c, ctx);
        requests::ask_agent(
            &mut p,
            &id,
            Role::Foreman,
            "Plan the next deliverable",
            &format!(
                "Read the committed diff from {start} through {head}. Settle questions and recap the standalone plan for {name}."
            ),
        );
    } else if let Some(i) = next {
        plan.current = i;
        p.put_card(c);
        requests::ask_build(&mut p, &id, "Continue with the current approved deliverable using plan.assign.");
    } else {
        p.put_card(c);
        requests::ask_build(
            &mut p,
            &id,
            "All deliverables are verified. Merge the base tip, run the final checks and touched-file tests, and submit the combined change with `built`.",
        );
    }
    let mut decision =
        Decision::ok(json!({"plan.verify": {"card": id, "deliverable": assignment.deliverable, "head": head}}));
    p.finish(&mut decision);
    decision
}

pub(super) fn captured(state: &State, c: &mut Card, bundle: &JobId, head: &Sha) {
    if !c.gates.clean {
        return;
    }
    let Some(Purpose::Bundle { writer: Some(writer), .. }) = state.jobs.get(bundle).and_then(|j| j.purpose.as_ref())
    else {
        return;
    };
    if let Some(a) = c.assignment.as_mut().filter(|a| a.reported.as_ref() == Some(writer)) {
        a.captured = Some(head.clone());
    }
}

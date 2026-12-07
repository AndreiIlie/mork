//! A plat card's hard plat verify findings with delegation off (fac-946): held on an ask until the operator sends them
//! to the builder (Fix code) or has plat amend the plan to the built code and approve it again (Accept & amend map).

use mork_types::ask::{AskKind, Color};
use mork_types::card::{Card, PlatMismatch, Stage};
use mork_types::command::MismatchChoice;
use mork_types::work::Purpose;
use mork_types::{AskId, CardId, Sha};
use serde_json::json;

use super::plat;
use crate::decide::{Ctx, Decision};
use crate::messages::asks::{self, Raise};
use crate::post::Poster;
use crate::state::State;

// The headline of the request to commit the plan plat amended in an in-repo map.
const COMMIT: &str = "Commit the amended plat plan";

/// Holds `head`'s hard findings on a new ask in the card's room; the builder gets no fix request meanwhile.
pub(super) fn hold(p: &mut Poster<'_>, c: Card, head: &Sha, findings: &[String]) {
    let held = PlatMismatch { head: head.clone(), ask: AskId::default(), findings: findings.to_vec() };
    raise(p, c, held, "");
}

fn raise(p: &mut Poster<'_>, mut c: Card, mut held: PlatMismatch, lead: &str) {
    let (id, n) = (c.id.clone(), plat::current(&c));
    asks::close(p, id.as_str(), &[AskKind::PlatMismatch]);
    let count = held.findings.len();
    let s = if count == 1 { "" } else { "es" };
    let text = format!(
        "{lead}plat verify found {count} hard mismatch{s} between D{n}'s build ({}) and its approved plat \
         plan:\n\n{}\n\nFix code sends them to the builder to fix. Accept & amend map rewrites D{n}'s plat plan to match \
         the built code and approves it again.",
        held.head.short(),
        plat::numbered(&held.findings)
    );
    // The card waits in Build, where a fix would take it, with nothing of the checks running.
    c.stage = Stage::Build;
    held.ask = asks::raise(p, Raise::new(id.as_str(), AskKind::PlatMismatch, Color::Yellow, text));
    c.gates.plat_mismatch = Some(held);
    p.put_card(c);
}

/// Closes a held mismatch's ask and forgets it: its head moved, or its submission or its card went.
pub(crate) fn withdraw(p: &mut Poster<'_>, c: &mut Card) {
    if c.gates.plat_mismatch.take().is_some() {
        asks::close(p, c.id.as_str(), &[AskKind::PlatMismatch]);
    }
}

/// The card stops while its ask waits: the ask closes, and `resume` verifies the head again, which raises it anew.
pub(super) fn stopped(p: &mut Poster<'_>, c: &mut Card) {
    if waiting(p, c).is_some() {
        withdraw(p, c);
        c.gates.checks_waiting = c.head.clone();
    }
}

// The held mismatch whose ask still waits on the card's head.
fn waiting(p: &Poster<'_>, c: &Card) -> Option<PlatMismatch> {
    let held = c.gates.plat_mismatch.clone().filter(|m| c.head.as_ref() == Some(&m.head))?;
    p.get_ask(held.ask.as_str()).is_some_and(|a| a.open).then_some(held)
}

/// `plat.mismatch <card> <ask> fix|amend`: the operator's answer to the card's open mismatch ask, and no other.
pub(super) fn answer(state: &State, card: &CardId, ask: &AskId, choice: MismatchChoice, ctx: Ctx<'_>) -> Decision {
    let id = CardId::new(card.as_str().to_lowercase());
    let Some(mut c) = state.cards.get(&id).cloned() else {
        return Decision::refused(format!("no card `{card}`"));
    };
    if c.paused {
        return Decision::refused(format!("{id} is paused: `resume {id}` first"));
    }
    let mut p = Poster::for_ctx(state, ctx);
    let Some(held) = waiting(&p, &c).filter(|m| m.ask == *ask) else {
        return Decision::refused(format!("{id} has no open plat mismatch ask `{ask}`"));
    };
    if choice == MismatchChoice::Amend {
        if crate::agents::checkout::written(state, &id) {
            return Decision::refused(format!(
                "{id}'s builder is writing its checkout, which plat amend reads: choose again once its turn has ended and \
                 its head is captured"
            ));
        }
        if !c.gates.clean {
            return Decision::refused(format!(
                "{id}'s checkout has uncommitted changes. The builder must leave it clean before plat can amend the built head."
            ));
        }
    }
    asks::close_one(&mut p, held.ask.as_str());
    let chose = match choice {
        MismatchChoice::Fix => {
            c.gates.plat_mismatch = None;
            plat::send_back(&mut p, c, plat::FINDINGS, &plat::fix_text(&held.findings));
            "fix"
        }
        MismatchChoice::Amend => {
            let purpose = Purpose::PlatAmend { card: id.clone(), deliverable: plat::current(&c) };
            crate::queue::leases::start_job(&mut p, purpose, ctx);
            "amend"
        }
    };
    let mut decision = Decision::ok(json!({"plat.mismatch": {"card": id.as_str(), "choice": chose}}));
    p.finish(&mut decision);
    decision
}

/// Whether the card's amend is owed or running: its builder's turns wait, as the job writes the plan.
pub(super) fn amending(w: &Purpose, card: &CardId) -> bool {
    matches!(w, Purpose::PlatAmend { card: id, .. } if id == card)
}

/// plat amend's result: whether it amended, and plat's lines.
pub(crate) fn amend_ended(p: &mut Poster<'_>, c: Card, purpose: &Purpose, v: &serde_json::Value, ctx: Ctx<'_>) {
    let lines: Vec<String> = serde_json::from_value(v["lines"].clone()).unwrap_or_default();
    amended(p, c, purpose, v["amended"].as_bool() == Some(true), &lines, ctx);
}

/// plat amend ended for a mismatch still held on the card's head. Amended, a store's plan is verified again at once and
/// an in-repo one's is the builder's to commit; refused or failed, the ask is raised again under `lines`.
pub(crate) fn amended(p: &mut Poster<'_>, mut c: Card, purpose: &Purpose, done: bool, lines: &[String], ctx: Ctx<'_>) {
    let Purpose::PlatAmend { deliverable, .. } = purpose else { return };
    let Some(held) = c.gates.plat_mismatch.clone().filter(|m| c.head.as_ref() == Some(&m.head)) else { return };
    if !done {
        let lead = format!("plat didn't amend D{deliverable}'s plan:\n\n{}\n\n", lines.join("\n"));
        return raise(p, c, held, &lead);
    }
    c.gates.plat_mismatch = None;
    p.journal("plat.amended", Some(c.id.as_str()), json!({"deliverable": deliverable}));
    if plat::in_repo(&c, ctx.config.projects.get(&c.project)) {
        let text = format!(
            "{COMMIT}: the operator accepted D{deliverable}'s built code, and plat amended its plan at \
             `.plat/plans/{}.json` and approved it again.\n\nCommit that file exactly as amended, then answer `built` \
             again.",
            c.id
        );
        return plat::send_back(p, c, COMMIT, &text);
    }
    match c.gates.rollover.take() {
        Some(next) => plat::rollover(p, c, next, ctx),
        None => super::gates::start_checks(p, c, ctx),
    }
}

/// Delegation turned on while the ask waits: its findings go to the builder, as they would have with it on.
pub(crate) fn release_on_delegate(p: &mut Poster<'_>, card: &CardId) {
    let Some(mut c) = p.card(card) else { return };
    let Some(held) = waiting(p, &c) else { return };
    asks::close_one(p, held.ask.as_str());
    c.gates.plat_mismatch = None;
    plat::send_back(p, c, plat::FINDINGS, &plat::fix_text(&held.findings));
}

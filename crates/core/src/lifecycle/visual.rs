//! A card's visual mode (fac-258): its outline and plans wait for the operator's own approve. The operator's switch on
//! a live full card, any time; an orchestrator's only as it starts one (`start --visual`).

use mork_types::CardId;
use mork_types::card::{Card, Mode, Stage};
use mork_types::reply::Role;
use mork_types::state::{Agent, Job, Message, Sender};
use serde_json::json;

use crate::decide::{Ctx, Decision};
use crate::messages::places::Who;
use crate::messages::requests::{ask_agent, tell_agent};
use crate::post::Poster;
use crate::state::State;

// Posted to a builder already at brief when visual mode turns on: a recap counts only from a turn launched after it.
const ON: &str = "Visual approval is on";

/// At brief, visual mode asks for the recap again. During an approved build it applies to the next plan.
pub(super) fn toggle(state: &State, card: &CardId, on: bool, ctx: Ctx<'_>) -> Decision {
    let id = CardId::new(card.as_str().to_lowercase());
    let Some(c) = state.cards.get(&id) else {
        return Decision::refused(format!("no card `{card}` in the state: a started card takes visual mode"));
    };
    if let Err(why) = takes(c) {
        return Decision::refused(why);
    }
    if on && state.sandboxes.contains_key(&id) {
        return Decision::refused(format!("{id}'s builder runs in a sandbox, which visual mode doesn't cover"));
    }
    if on && crate::container::clones::owns(c) {
        return Decision::refused(format!("{id}'s builder runs in a container, which visual mode doesn't cover"));
    }
    let mut p = Poster::for_ctx(state, ctx);
    p.journal("visual", Some(id.as_str()), json!({"visual": on}));
    if c.visual != on {
        let (level, rule) = toggle_rule(on);
        let text = format!("The operator turned {id}'s visual mode {level}.\n{rule}");
        tell_agent(&mut p, &id, Role::Builder, "Visual mode changed", &text);
    }
    let was = c.visual;
    let c = Card { visual: on, ..c.clone() };
    if !on && was && at_brief(&c) {
        turned_off(&mut p, c, ctx);
    } else if on && !was && at_brief(&c) {
        turned_on(&mut p, c);
    } else {
        p.put_card(c);
    }
    let mut d = Decision::ok(json!({"visual": {"card": id.as_str(), "visual": on}}));
    p.finish(&mut d);
    d
}

fn toggle_rule(on: bool) -> (&'static str, String) {
    if !on {
        return (
            "off",
            "A waiting deliverable plan starts the build under the outline's approval once its questions are settled. A \
             waiting outline is offered again, for the project's orchestrator or the operator to approve."
                .to_owned(),
        );
    }
    (
        "on",
        "The operator alone approves the card's outline and each deliverable's plan. At brief, any waiting recap is \
         withdrawn and you are asked to recap again. During an approved build, it applies from the next plan."
            .to_owned(),
    )
}

// A waiting recap changes its approver only while the specification is agreed (fac-636).
fn at_brief(c: &Card) -> bool {
    c.stage == Stage::Brief
}

// Only a live full card has a visual mode: report and review cards have no outline or plan to approve (fac-688).
fn takes(c: &Card) -> Result<(), String> {
    if c.mode != Mode::Full {
        return Err(format!(
            "{} is a {} card: only a full card has a visual mode",
            c.id,
            crate::lifecycle::facts::mode_word(c.mode)
        ));
    }
    if !c.stage.is_live() {
        return Err(format!("{} has ended: it is {}", c.id, c.stage.as_str()));
    }
    Ok(())
}

pub(crate) fn inherited(mode: Mode, prior: Option<&Card>) -> bool {
    mode == Mode::Full && prior.is_some_and(|c| c.visual)
}

/// A run's visual mode: asked by its start, or carried from the card's last run, on a full card alone.
pub(super) fn of_run(run: &Card, asked: bool, prior: Option<&Card>) -> Result<bool, String> {
    if asked && run.mode != Mode::Full {
        return Err(format!(
            "`--visual` is a full card's: a {} card has no visual mode",
            crate::lifecycle::facts::mode_word(run.mode)
        ));
    }
    Ok(asked || inherited(run.mode, prior))
}

/// A visual card seat's line on who approves it, at its session's start.
pub(crate) fn line(state: &State, a: &Agent) -> Option<String> {
    let id = crate::messages::places::card_of(state, &a.place)?;
    let c = state.cards.get(&id).filter(|c| c.visual && c.mode == Mode::Full)?;
    Some(format!("{} is a visual card: the operator alone approves its outline and each deliverable's plan.", c.id))
}

/// Withholds a visual card's recap made by a turn launched before visual mode turned on, telling its specification
/// holder why: whether it was withheld.
pub(super) fn recap_withheld(p: &mut Poster<'_>, c: &Card, who: &Who, job: &Job) -> bool {
    if !c.visual || who.role != Role::Builder {
        return false;
    }
    let turned = |m: &&Message| m.seq >= c.first_seq && m.from == Sender::Engine && m.headline == ON;
    let last = p.state.messages_in(&c.id).filter(turned).last().map(|m| m.seq);
    if !last.is_some_and(|seq| job.seen.is_none_or(|seen| seen <= seq)) {
        return false;
    }
    let text = "This turn began before visual mode was turned on. Recap again in your next turn, for the operator's own approval.";
    tell_agent(p, &c.id, Role::Builder, "recap not offered: visual mode turned on", text);
    p.journal("brief.withheld", Some(c.id.as_str()), json!({"visual": true}));
    true
}

// Turning visual mode on withdraws the nonvisual draft: only a recap made for the operator's approval is offered.
fn turned_on(p: &mut Poster<'_>, mut c: Card) {
    super::brief::redraft(p, &mut c);
    let id = c.id.clone();
    p.put_card(c);
    let text = format!(
        "{id} is a visual card now: the operator alone approves its outline and each deliverable's plan. A recap from a \
         turn that began before this request isn't offered. Continue the brief and recap again."
    );
    ask_agent(p, &id, Role::Builder, ON, &text);
}

// The outline's approval covers a waiting deliverable plan once its questions are settled.
fn turned_off(p: &mut Poster<'_>, mut c: Card, ctx: Ctx<'_>) {
    let waiting = c.recap;
    p.put_card(c.clone());
    if waiting {
        if super::facts::outline_approved(&c)
            && let Some(approval) = c.approval.clone()
        {
            if super::brief::withhold_for_answer(p, &mut c) {
                p.put_card(c);
            } else {
                super::brief::auto_approve(p, c, approval, ctx);
            }
        } else {
            super::brief::offer(p, &mut c, None);
            p.put_card(c);
        }
    }
}

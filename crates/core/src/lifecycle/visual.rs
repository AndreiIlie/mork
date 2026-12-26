//! A card's visual mode (fac-258): the operator's switch on a live full card, any time; an orchestrator's only
//! as it starts one (`start --visual`). Its mock opens for the builder at brief (fac-636, fac-916).

use mork_types::CardId;
use mork_types::card::{Card, Mock, MockStep, Mode, Stage};
use mork_types::config::Config;
use mork_types::reply::Role;
use mork_types::state::{Job, Message, Sender};
use serde_json::json;

use super::mock::{self, FOLDER};
use crate::decide::{Ctx, Decision};
use crate::messages::places::Who;
use crate::messages::requests::{ask_agent, tell_agent};
use crate::post::Poster;
use crate::state::State;

// Posted to a holder already at brief when visual mode opens its mock: a recap counts only from a turn launched after it.
const OPENED: &str = "The mock is open";

/// At brief, visual mode opens the shared mock. During an approved build it applies to the next plan.
pub(super) fn toggle(state: &State, card: &CardId, on: bool, ctx: Ctx<'_>) -> Decision {
    let id = CardId::new(card.as_str().to_lowercase());
    let Some(c) = state.cards.get(&id) else {
        return Decision::refused(format!("no card `{card}` in the state: a started card takes visual mode"));
    };
    if let Err(why) = takes(c) {
        return Decision::refused(why);
    }
    if on && state.sandboxes.contains_key(&id) {
        return Decision::refused(format!("{id}'s builder runs in a sandbox, where no mock can be made"));
    }
    if on && crate::container::clones::owns(c) {
        return Decision::refused(format!("{id}'s builder runs in a container, where no mock can be made"));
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
    if !on && mock::open(&c) {
        mock::end(&mut p, c, MockStep::Skipped);
    } else if !on && was && at_brief(&c) {
        turned_off(&mut p, c, ctx);
    } else if on && !was && at_brief(&c) {
        turned_on(&mut p, c, ctx);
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
            "The mock ends. A waiting deliverable plan starts the build under the outline's approval once its questions \
             are settled. A waiting outline needs approve without a mock, and a reopened mock resumes the build."
                .to_owned(),
        );
    }
    (
        "on",
        "At brief, the shared mock opens for you: in the first session for today's pages and the rough screens the \
         outline needs, in a deliverable's planning for the screens it changes. During an approved build, the mock \
         opens when planning begins again, and the operator approves the next plan with it."
            .to_owned(),
    )
}

// Visual mode's brief-time mock opens or ends only while the specification is agreed (fac-636).
fn at_brief(c: &Card) -> bool {
    c.stage == Stage::Brief
}

// Only a live full card has a visual mode: report, spec and review cards build nothing to look at (fac-688).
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

/// Opens a visual card's mock for its builder at brief, its host's port taken; its caller stages the card.
pub(super) fn open(p: &mut Poster<'_>, c: &mut Card, ctx: Ctx<'_>) {
    let port = c.mock.and_then(|m| m.port).or_else(|| super::start::port(p, ctx));
    c.mock = Some(Mock { step: MockStep::Open, port, ..Mock::default() });
    // A brief-time opening: the strip's mock lights only at build.
    p.journal("mock.opened", Some(c.id.as_str()), json!({"port": port, "brief": true}));
}

/// Reopens the shared mock for the next plan, or opens it when visual mode was enabled during build.
pub(super) fn planning(p: &mut Poster<'_>, mut c: Card, ctx: Ctx<'_>) {
    if c.visual {
        match c.mock.as_mut() {
            Some(m) if m.step == MockStep::Approved => m.step = MockStep::Open,
            None | Some(Mock { step: MockStep::Skipped, .. }) => open(p, &mut c, ctx),
            Some(_) => {}
        }
    }
    p.put_card(c);
}

/// The open mock's words in a request to its builder at brief: where it is and how it is served.
pub(super) fn mock_words(c: &Card, config: &Config) -> String {
    format!("{} is a visual card: its mock is open in your clone's `{FOLDER}/`, {}.", c.id, mock::served(c, config))
}

/// Withholds a visual card's recap made by a turn launched before visual mode opened its mock, telling its
/// specification holder why: whether it was withheld.
pub(super) fn recap_withheld(p: &mut Poster<'_>, c: &Card, who: &Who, job: &Job) -> bool {
    if !c.visual || who.role != Role::Builder {
        return false;
    }
    let opened = |m: &&Message| m.seq >= c.first_seq && m.from == Sender::Engine && m.headline == OPENED;
    let last = p.state.messages_in(&c.id).filter(opened).last().map(|m| m.seq);
    if !last.is_some_and(|seq| job.seen.is_none_or(|seen| seen <= seq)) {
        return false;
    }
    let text = "This turn began before the mock opened, so follow the visual brief in your next turn to draft the mock and recap.";
    tell_agent(p, &c.id, Role::Builder, "recap not offered: the mock first", text);
    p.journal("brief.withheld", Some(c.id.as_str()), json!({"visual": true}));
    true
}

// Restoring visual mode withdraws the nonvisual draft and gives the builder a turn with the editable mock.
fn turned_on(p: &mut Poster<'_>, mut c: Card, ctx: Ctx<'_>) {
    super::brief::redraft(p, &mut c);
    let id = c.id.clone();
    planning(p, c, ctx);
    if let Some(c) = p.card(&id).filter(mock::briefing) {
        let text = format!(
            "{} A recap from a turn that began before this request isn't offered. Continue the brief.",
            mock_words(&c, ctx.config)
        );
        ask_agent(p, &id, Role::Builder, OPENED, &text);
    }
}

// The outline's approval covers a waiting deliverable plan once its questions are settled.
fn turned_off(p: &mut Poster<'_>, mut c: Card, ctx: Ctx<'_>) {
    let id = c.id.clone();
    let open = c.mock.as_mut().filter(|m| m.step == MockStep::Open);
    let ended = open.map(|m| m.step = MockStep::Skipped).is_some();
    let waiting = c.recap;
    p.put_card(c.clone());
    if ended {
        p.journal("mock.ended", Some(id.as_str()), json!({"step": MockStep::Skipped}));
    }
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
            super::brief::offer(p, &mut c, ctx, None);
            p.put_card(c);
        }
    }
}

// A container that can't be used, that Docker lost, or whose seat or run has ended: what waits for `resume`, and its
// removal once its builder's unfinished work is kept.

use mork_types::action::ActionWhat;
use mork_types::ask::{Ask, AskKind, Color};
use mork_types::container::{Container, Phase};
use mork_types::mini::Recorded;
use mork_types::state::{Agent, AgentStatus, Settlement};
use mork_types::{AgentKey, CardId};
use serde_json::{Value, json};

use super::{clones, of_seat, put, rounds, verify};
use crate::decide::Ctx;
use crate::messages::asks::{self, Raise};
use crate::messages::places::card_of;
use crate::post::Poster;
use crate::state::{Change, State};
use mork_types::card::{Card, Mode, Stage};

fn waits(a: &Agent) -> bool {
    a.owed.is_some() && !matches!(a.status, AgentStatus::Working { .. } | AgentStatus::Cut)
}

fn lives_for(p: &Poster<'_>, a: &Agent, c: &Container) -> bool {
    a.retiring.is_none() && p.card(&c.card).is_some_and(|k| k.run == c.run && k.stage.is_live())
}

pub(super) fn on_failed(p: &mut Poster<'_>, c: &Container, words: &str, gone: bool) {
    if let Some(tag) = c.candidate {
        return verify::held(p, &c.card, tag, words);
    }
    clones::unrun(p, c, words);
    let Some(a) = p.agent(&c.agent) else { return };
    // A turn lost in it raises its own ask, and its end handles a gone container.
    if waits(&a) && gone && lives_for(p, &a, c) {
        let text = gone_text(p, &a, &c.name);
        held(p, a, words, text);
    } else if waits(&a) || (!gone && rounds::asks(p, &c.card, &a)) {
        hold(p, a, words);
    } else if gone && !matches!(a.status, AgentStatus::Working { .. }) && lives_for(p, &a, c) {
        let mut a = a;
        a.paused = true;
        if !matches!(a.status, AgentStatus::Cut) {
            gone_ask(p, &a, &c.name);
        }
        p.put_agent(a);
    }
}

/// What `resume` does for a seat whose turn was lost with its container, which Docker may not have said yet.
pub(crate) fn anew(p: &Poster<'_>, a: &Agent) -> String {
    let within = of_seat(p.state, a).is_some_and(|c| lives_for(p, a, c));
    let new = within.then(|| clones::replaced_words(p, a));
    new.map_or(String::new(), |made| format!(" If its container is gone from Docker, that makes a new {made}."))
}

fn gone_text(p: &Poster<'_>, a: &Agent, name: &str) -> String {
    format!(
        "{}'s container {name} is gone from Docker. Nothing more runs until `resume --agent {}`, which makes a new \
         {}.",
        a.key,
        a.key,
        clones::replaced_words(p, a)
    )
}

fn gone_ask(p: &mut Poster<'_>, a: &Agent, name: &str) {
    let place = card_of(p.state, &a.place).map_or_else(|| a.place.to_string(), |c| c.to_string());
    let mut r = Raise::new(&place, AskKind::Error, Color::Red, gone_text(p, a, name));
    r.agent = Some(a.key.clone());
    asks::raise(p, r);
}

/// A turn ended: if its container is gone from Docker, keep it paused behind a red ask until `resume`.
pub(crate) fn settled(p: &mut Poster<'_>, a: &mut Agent) {
    let Some(c) = of_seat(p.state, a).filter(|c| c.phase == Phase::Gone) else { return };
    if !lives_for(p, a, c) {
        return;
    }
    a.paused = true;
    if !matches!(a.status, AgentStatus::Cut) {
        gone_ask(p, a, &c.name);
    }
}

// How the ask of a hold begins, by which `resume` knows it from the seat's other error asks.
fn unusable(key: &AgentKey) -> String {
    format!("{key}'s container can't be used: ")
}

// The seat's turn stays owed behind a red ask until `resume`; a closing turn is given up.
pub(super) fn hold(p: &mut Poster<'_>, a: Agent, words: &str) {
    if a.retiring.is_some() {
        let how = Settlement::Failed { words: words.to_owned() };
        return crate::agents::closing::settled(p, a, &how);
    }
    let text =
        format!("{}{words}. Nothing of it runs on the host; `resume --agent {}` tries again.", unusable(&a.key), a.key);
    held(p, a, words, text);
}

/// Pauses a seat, a turn it is owed still owed, behind a red ask with `text`.
pub(crate) fn held(p: &mut Poster<'_>, mut a: Agent, words: &str, text: String) {
    let place = card_of(p.state, &a.place).map_or_else(|| a.place.to_string(), |c| c.to_string());
    let mut r = Raise::new(&place, AskKind::Error, Color::Red, text);
    r.agent = Some(a.key.clone());
    a.paused = true;
    // With no turn owed none failed, and `resume` has none to run again.
    if a.owed.is_some() {
        a.status = AgentStatus::Error { words: words.to_owned() };
    }
    p.put_agent(a);
    asks::raise(p, r);
}

/// The engine started: each container is checked again before its seat's next turn, and stopped containers of
/// completed PR reviews whose Mini-Mork protocol this build doesn't speak are discarded.
pub(crate) fn started(p: &mut Poster<'_>) {
    let up: Vec<Container> = p.state.containers.values().filter(|c| c.up).cloned().collect();
    for c in up {
        put(p, Container { up: false, ..c });
    }
    let incompatible: Vec<Container> = p
        .state
        .containers
        .values()
        .filter(|c| upgrade_discardable(p.state, c))
        .filter(|c| c.protocol.is_none_or(|proto| !mork_types::mini::PROTOCOLS.contains(&proto)))
        .cloned()
        .collect();
    for c in incompatible {
        remove(p, c);
    }
}

fn is_parkable(card: Option<&Card>, agent: Option<&Agent>, c: &Container) -> bool {
    if c.candidate.is_some() || c.id.is_none() || !matches!(c.phase, Phase::Live | Phase::Stopping | Phase::Stopped) {
        return false;
    }
    if !agent.is_some_and(|a| a.retiring.is_none()) {
        return false;
    }
    card.is_some_and(|k| {
        k.run == c.run
            && k.stage == Stage::Done
            && k.mode == Mode::Review
            && k.pr.is_some()
            && crate::reviews::gate::subject_of(k).is_none()
            && k.review.as_deref().is_some_and(|r| r.finished.is_some() && !r.pr_closed)
    })
}

/// Whether a completed standalone PR review keeps this seat container stopped while its PR stays open.
pub(super) fn parkable(state: &State, c: &Container) -> bool {
    is_parkable(state.cards.get(&c.card), state.agents.get(&c.agent), c)
}

/// Whether an incompatible upgrade may discard this container instead of refusing: only a stopped seat container of a
/// completed standalone PR review with nothing running or owed.
pub fn upgrade_discardable(state: &State, c: &Container) -> bool {
    c.phase == Phase::Stopped && !in_use(state, c) && !clones::working(state, &c.agent) && parkable(state, c)
}

/// Whether the card still has any kept seat container that isn't retiring.
pub(crate) fn has_kept(state: &State, card: &CardId) -> bool {
    state.containers.values().any(|c| c.card == *card && c.candidate.is_none() && c.phase != Phase::Retiring)
}

/// Carries a PR review's kept seat containers from `old_run` into `new_run`.
pub(crate) fn carry(p: &mut Poster<'_>, card: &CardId, old_run: u32, new_run: u32) {
    let kept: Vec<Container> = p
        .state
        .containers
        .values()
        .filter(|c| {
            c.card == *card
                && c.run == old_run
                && c.candidate.is_none()
                && matches!(c.phase, Phase::Live | Phase::Stopping | Phase::Stopped)
                && p.remaining_agent(&c.agent).is_some_and(|a| crate::agents::closing::kept(&a))
        })
        .cloned()
        .collect();
    for mut c in kept {
        c.run = new_run;
        // A container caught mid-stop is wanted again for the new run, so it is no longer stopping.
        if c.phase == Phase::Stopping {
            c.phase = Phase::Live;
            c.up = false;
        }
        put(p, c);
    }
}

/// `resume` answers the seat's ask that its container can't be used. If Docker lost the container, the seat's other error
/// asks and its cut asks are answered too, and its next turn gets a new one.
pub(crate) fn resumed(p: &mut Poster<'_>, a: &Agent, ctx: Ctx<'_>) {
    tried_again(p, &a.key);
    let Some(c) = of_seat(p.state, a).filter(|c| c.phase == Phase::Gone && !in_use(p.state, c)).cloned() else {
        return;
    };
    asks::close_of_agent(p, &a.key, &[AskKind::Error, AskKind::Cut]);
    let card = c.card.clone();
    remove(p, c);
    clones::replaced(p, a, &card, ctx);
}

// Left open, the ask would swallow the same failure's next one: an open ask isn't raised twice in the same words.
fn tried_again(p: &mut Poster<'_>, key: &AgentKey) {
    let begins = unusable(key);
    let its = |x: &&Ask| x.open && x.kind == AskKind::Error && x.agent.as_ref() == Some(key);
    let open: Vec<_> = p.all_asks().filter(its).filter(|x| x.text.starts_with(&begins)).map(|x| x.id.clone()).collect();
    for id in open {
        asks::close_one(p, id.as_str());
    }
}

fn in_use(state: &State, c: &Container) -> bool {
    clones::busy(state, c) || state.jobs.values().any(|j| j.settled.is_none() && j.owner == c.agent)
}

// Whether its seat may still have a turn in it, or waits for `resume` to replace it.
fn needed(p: &Poster<'_>, c: &Container) -> bool {
    if in_use(p.state, c) {
        return true;
    }
    if let Some(tag) = c.candidate {
        return verify::needed(p, c, tag);
    }
    if clones::working(p.state, &c.agent) {
        return true;
    }
    let Some(a) = p.remaining_agent(&c.agent) else { return false };
    p.card(&c.card).is_some_and(|k| k.run == c.run && (k.stage.is_live() || a.retiring.is_some()))
}

/// Stops completed PR reviews' idle seat containers and retires every other container whose seat, run or candidate has ended.
pub(crate) fn retire(p: &mut Poster<'_>) {
    let idle: Vec<Container> =
        p.state.containers.values().filter(|c| c.phase != Phase::Retiring && !needed(p, c)).cloned().collect();
    for c in idle {
        if is_parkable(p.card_ref(c.card.as_str()), p.remaining_agent(&c.agent).as_ref(), &c) {
            if c.phase == Phase::Live {
                put(p, Container { phase: Phase::Stopping, up: false, ..c });
            }
        } else {
            remove(p, c);
        }
    }
}

pub(super) fn remove(p: &mut Poster<'_>, c: Container) {
    let keep = clones::kept(p, &c);
    let (card, name, recorded) = (c.card.clone(), c.name.clone(), Recorded::of(&c));
    let what = ActionWhat::RemoveContainer { card, name, recorded, keep };
    put(p, Container { phase: Phase::Retiring, up: false, ..c });
    p.act(what);
}

/// Its removal ended, by Mork or by the operator's word. What it kept of a builder's clone is filed as the card's handoff.
pub(crate) fn removed(p: &mut Poster<'_>, card: &CardId, name: &str, how: &Value) {
    if let Some(c) = p.state.containers.get(name) {
        crate::memory::handed_off(p, card, c.run, how);
        p.journal("container.removed", Some(card.as_str()), json!({"name": name, "result": how}));
        p.other.push(Change::RemoveContainer { name: name.to_owned() });
    }
}

//! The clones of a full card whose seats run in containers: one in each seat's container, made from a known commit. The
//! builder's alone is ever read back. Mork's own work there and the seat's turns take turns.

use mork_types::card::{Card, Mode, Stage};
use mork_types::container::{Container, Phase};
use mork_types::mini::Keep;
use mork_types::reply::Role;
use mork_types::state::{Agent, Job, Settlement};
use mork_types::work::{CloneStatus, Purpose};
use mork_types::{AgentKey, CardId, Sha};
use serde_json::json;

use super::{is_up, of_seat, put};
use crate::agents::turns;
use crate::decide::{Ctx, Intent};
use crate::messages::places::card_of;
use crate::messages::requests;
use crate::post::Poster;
use crate::state::State;

/// Whether the card's seats have clones of their own in their containers, and the host none.
pub fn owns(card: &Card) -> bool {
    card.contained && card.mode == Mode::Full
}

/// Why a full card can't start in a container project: what it needs would come from, or run on, the host.
pub(crate) fn startable(c: &Card, ctx: Ctx<'_>) -> Result<(), String> {
    let Some(p) = ctx.config.projects.get(&c.project).filter(|_| owns(c)) else { return Ok(()) };
    let why = if p.forge.hosted() {
        format!("it is on {}, and only a project with a local forge can yet", p.forge.label())
    } else if !p.copy.is_empty() {
        "it lists `copy` files, which come from your own checkout and would have to leave it".to_owned()
    } else if ctx.config.mork.project.as_ref() == Some(&c.project) {
        "it is Mork's own project, whose landed commits are built on the host".to_owned()
    } else {
        return Ok(());
    };
    let project = &c.project;
    Err(format!(
        "{project} runs its seats in containers ([projects.{project}.container]), so no full card starts there: {why}"
    ))
}

/// The one seat whose commits are taken: the card's builder in its room.
pub fn builder(card: &CardId) -> AgentKey {
    requests::agent_of(card, Role::Builder).key
}

/// Where a seat's clone is in its container.
pub fn place(project: &str) -> String {
    format!("/work/{project}")
}

/// Whether the seat has, or will have, a clone in its container.
pub fn has(state: &State, a: &Agent) -> bool {
    card_of(state, &a.place).and_then(|c| state.cards.get(&c)).is_some_and(owns)
}

// The last commit taken from the builder, or the one its first clone started at.
fn last(c: &Card) -> Option<&Sha> {
    c.head.as_ref().or(c.seeded.as_ref())
}

fn seat_of(state: &State, w: &Purpose) -> Option<AgentKey> {
    w.card().and_then(|c| state.cards.get(c)).filter(|c| owns(c))?;
    w.contained_seat()
}

// Whether work `of` is asked for, by this decision too, owed or running.
fn pending(p: &Poster<'_>, of: impl Fn(&Purpose) -> bool) -> bool {
    crate::queue::refresh::pending(p, of)
}

/// Whether work of Mork's own is owed or runs in the seat's container.
pub(super) fn working(state: &State, key: &AgentKey) -> bool {
    let of = |w: &Purpose| seat_of(state, w).as_ref() == Some(key);
    state.owed_work.values().any(of)
        || state.jobs.values().any(|j| j.settled.is_none() && j.purpose.as_ref().is_some_and(of))
}

/// The seats whose container is wanted for owed work. An ended card's work gets no container it hasn't.
pub(super) fn owed_seats(state: &State) -> impl Iterator<Item = &Agent> {
    let seat = |w: &Purpose| {
        let a = state.agents.get(&seat_of(state, w)?)?;
        let live = w.card().and_then(|c| state.cards.get(c)).is_some_and(|c| c.stage.is_live());
        (live || of_seat(state, a).is_some()).then_some(a)
    };
    state.owed_work.values().filter_map(seat)
}

// The commit the seat's clone lacks: the one it is made at, or a newer one of the builder's.
fn behind(state: &State, a: &Agent) -> Option<Sha> {
    let card = state.cards.get(&card_of(state, &a.place)?).filter(|c| owns(c))?;
    let c = of_seat(state, a)?;
    let newest = last(card)?;
    let lacks = c.stands.is_none() || (a.key != builder(&card.id) && c.given.as_ref() != Some(newest));
    lacks.then(|| newest.clone())
}

/// Whether the seat's turn waits for its clone or for Mork's own work beside it.
pub(super) fn waits(state: &State, a: &Agent) -> bool {
    if !has(state, a) {
        return false;
    }
    let unmade = of_seat(state, a).is_none_or(|c| c.stands.is_none());
    working(state, &a.key) || (a.retiring.is_none() && (unmade || behind(state, a).is_some()))
}

/// Owes each seat that waits for nothing else its clone, or the commit its clone lacks.
pub(crate) fn owe(p: &mut Poster<'_>, ctx: Ctx<'_>) {
    let state = p.state;
    if !state.cards.values().any(owns) {
        return;
    }
    let mut seats: Vec<&Agent> = turns::wanted(state, ctx).filter(|a| a.retiring.is_none()).collect();
    seats.extend(owed_seats(state));
    for a in seats {
        let Some(card) = card_of(state, &a.place).and_then(|c| state.cards.get(&c)) else { continue };
        // The builder's first clone is its card's start.
        let ready = card.stage.is_live() && card.stage != Stage::Starting && of_seat(state, a).is_some_and(is_up);
        let of = |w: &Purpose| matches!(w, Purpose::SeatClone { agent, .. } if *agent == a.key);
        if let Some(at) = behind(state, a).filter(|_| ready && !pending(p, of)) {
            let purpose = Purpose::SeatClone { card: card.id.clone(), agent: a.key.clone(), at };
            p.intent(Intent::StartJob { purpose });
        }
    }
}

/// Where a piece of Mork's own work is done.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Work {
    /// On the host, as for a card whose clone is there.
    Host,
    /// In the container of this name, now.
    In(String),
    /// Its container isn't ready, or something else runs in it.
    Waits,
    /// Nowhere, with why: never on the host instead.
    Refused(String),
}

/// Where the work is done now.
pub fn work(state: &State, w: &Purpose) -> Work {
    let Some(card) = w.card().and_then(|c| state.cards.get(c)).filter(|c| owns(c)) else { return Work::Host };
    let Some(key) = w.contained_seat() else {
        return Work::Refused(format!("{} runs in containers, and nothing of it runs on the host", card.id));
    };
    let live = card.stage.is_live();
    let Some(c) = state.agents.get(&key).and_then(|a| of_seat(state, a)) else {
        return if live { Work::Waits } else { Work::Refused(format!("{key} has no container")) };
    };
    if c.phase == Phase::Gone {
        return Work::Refused(format!("Docker no longer has {key}'s container {}", c.name));
    }
    let reads = matches!(w, Purpose::Bundle { .. } | Purpose::Opening { .. });
    if reads && c.stands.is_none() && (!live || card.stage == Stage::Starting) {
        return Work::Refused(format!("{key} has no clone yet"));
    }
    let busy = |j: &Job| j.settled.is_none() && j.spec.container.as_ref().is_some_and(|x| x.name == c.name);
    if !is_up(c) || (reads && c.stands.is_none()) || state.jobs.values().any(busy) {
        return Work::Waits;
    }
    Work::In(c.name.clone())
}

fn stood(p: &mut Poster<'_>, key: &AgentKey, at: &Sha) {
    let Some(c) = p.state.agents.get(key).and_then(|a| of_seat(p.state, a)).cloned() else { return };
    let first = c.stands.is_none();
    let data = json!({"name": c.name, "agent": key, "at": at, "given": !first});
    p.journal("container.cloned", Some(c.card.as_str()), data);
    let stands = c.stands.clone().or_else(|| Some(at.clone()));
    put(p, Container { stands, given: Some(at.clone()), ..c });
}

/// The builder's first clone is made at `at`, where every other seat's starts until a commit is taken.
pub(crate) fn started_at(p: &mut Poster<'_>, card: &mut Card, at: &Sha) {
    if owns(card) {
        card.seeded = Some(at.clone());
        stood(p, &builder(&card.id), at);
    }
}

/// A seat's clone was made at `at`, or `at` was brought into it.
pub(crate) fn made(p: &mut Poster<'_>, key: &AgentKey, at: &Sha) {
    stood(p, key, at);
}

/// A seat's clone couldn't be made or brought up to date: the seat waits for `resume`.
pub(crate) fn unmade(p: &mut Poster<'_>, key: &AgentKey, words: &str) {
    if let Some(a) = p.agent(key) {
        super::hold(p, a, words);
    }
}

/// A head was taken from the builder's clone, which stands there.
pub(crate) fn taken(p: &mut Poster<'_>, card: &Card) {
    let (true, Some(head)) = (owns(card), &card.head) else { return };
    let key = builder(&card.id);
    if let Some(c) = p.state.agents.get(&key).and_then(|a| of_seat(p.state, a)).cloned() {
        put(p, Container { stands: Some(head.clone()), given: Some(head.clone()), ..c });
    }
}

/// The plan is approved: the builder is asked to build once its checkout was read as Mork left it.
pub(crate) fn open(p: &mut Poster<'_>, mut card: Card) {
    let purpose = Purpose::Opening { card: card.id.clone() };
    card.gates.opening = Some(String::new());
    p.put_card(card);
    p.intent(Intent::StartJob { purpose });
}

/// The builder's checkout was read: true once it is opened, else what changed goes back to the builder first.
pub(crate) fn read(p: &mut Poster<'_>, card: &mut Card, s: &CloneStatus) -> bool {
    let Some(told) = card.gates.opening.clone().filter(|_| card.stage == Stage::Build) else { return false };
    let at = last(card).cloned();
    if s.clean && s.head.is_some() && s.head == at {
        card.gates.opening = None;
        p.journal("checkout.opened", Some(card.id.as_str()), json!({"at": at}));
        return true;
    }
    let stands = at.as_ref().map_or("the commit it was made at", |a| a.as_str());
    let mut found = Vec::new();
    if s.head != at {
        found.push(format!("HEAD is at {}", s.head.as_ref().map_or("no commit", |h| h.as_str())));
    }
    if !s.clean {
        found.push(format!("these paths have uncommitted changes: {}", s.dirty.join(", ")));
    }
    let text = format!(
        "The plan is approved, but your checkout isn't as Mork left it: {}. Save what you still need, commits too, as \
         patches in `.git/mork/handoff/`, then put the branch back at {stands} with a clean tree. The request to build \
         follows once Mork has read it so, and you may apply your patches then.",
        found.join("; ")
    );
    // Told the same again, a builder that can't comply would run turn after turn.
    if told != text {
        requests::ask_agent(p, &card.id, Role::Builder, "Put your checkout back", &text);
        card.gates.opening = Some(text);
    }
    false
}

/// A turn of the builder ended while its checkout isn't opened yet: it is read again.
pub(crate) fn turn_ended(p: &mut Poster<'_>, job: &Job) {
    let card = card_of_seat(p, &job.owner).filter(|c| owns(c) && c.gates.opening.is_some() && c.stage == Stage::Build);
    if let Some(c) = card.filter(|c| builder(&c.id) == job.owner && !is_gone(p.state, &job.owner)) {
        p.intent(Intent::StartJob { purpose: Purpose::Opening { card: c.id } });
    }
}

fn card_of_seat(p: &Poster<'_>, key: &AgentKey) -> Option<Card> {
    crate::memory::seat_card(p.state, key).and_then(|c| p.card(&c.id))
}

/// Whether Docker no longer has the seat's container.
pub(crate) fn is_gone(state: &State, key: &AgentKey) -> bool {
    state.agents.get(key).is_some_and(|a| super::gone(state, a))
}

/// The container can't be used: its owed work ends with why. A clone owed to a seat is owed again after its `resume`.
pub(super) fn unrun(p: &mut Poster<'_>, c: &Container, words: &str) {
    let owed: Vec<Purpose> = p.state.owed_work.values().cloned().collect();
    for w in owed.into_iter().filter(|w| seat_of(p.state, w).as_ref() == Some(&c.agent)) {
        crate::decide::jobs::unrun(p, &w, words);
    }
}

/// Whether the work went with the builder's container: the seat's own ask says so, and `resume` starts from the last
/// commit taken.
pub(crate) fn lost(p: &mut Poster<'_>, card: &mut Card, w: &Purpose) -> bool {
    let reads = matches!(w, Purpose::Bundle { .. } | Purpose::Opening { .. });
    let key = builder(&card.id);
    let gone = p.state.containers.values().any(|c| c.agent == key && c.run == card.run && c.phase == Phase::Gone);
    if !owns(card) || !reads || !gone {
        return false;
    }
    let g = &mut card.gates;
    (g.built_pending, g.rollover, g.review_difficulty) = (false, None, None);
    true
}

/// What `resume` makes in place of the seat's lost container.
pub(super) fn replaced_words(p: &Poster<'_>, a: &Agent) -> String {
    let card = card_of(p.state, &a.place).and_then(|c| p.card(&c)).filter(owns);
    let Some(c) = card else { return "empty container and session".into() };
    let at = last(&c).map_or("the card's base".to_owned(), |s| s.to_string());
    if a.key == builder(&c.id) {
        return format!(
            "container and session, with a clone at {at}, the last commit Mork took: any work since then went with it"
        );
    }
    format!("container and session, with a clone at {at}")
}

/// A lost container of the builder's is being replaced: what was to be brought into its clone, or read there, is owed
/// again, and the builder is told what went, since a lost `built` leaves nothing else to wake it.
pub(super) fn replaced(p: &mut Poster<'_>, a: &Agent, card: &CardId) {
    let Some(c) = p.card(card).filter(|c| owns(c) && builder(card) == a.key) else { return };
    if let Some(at) = last(&c) {
        let text = format!(
            "Docker lost your container, so you are in a new one: a new session, and a clone at {at}, the last commit \
             Mork took from you. What you did since then went with the old one, a `built` that Mork hadn't taken yet \
             too. Look at where the card stands and do that work again."
        );
        requests::ask_agent(p, card, Role::Builder, "Your container was replaced", &text);
    }
    if c.gates.opening.is_some() {
        p.intent(Intent::StartJob { purpose: Purpose::Opening { card: card.clone() } });
    }
    crate::queue::joins::resumed(p, card);
    crate::queue::refresh::cloned(p, card, &Settlement::Applied);
}

/// What the removal of the builder's container keeps first. Nothing is left in one that Docker lost, and no other seat's
/// clone holds work.
pub(super) fn kept(p: &Poster<'_>, c: &Container) -> Option<Keep> {
    let card = p.card(&c.card).filter(owns)?;
    if c.agent != builder(&card.id) || c.phase == Phase::Gone || c.stands.is_none() {
        return None;
    }
    let had = [&card.head, &card.fork, &card.base_tip, &card.seeded, &c.stands];
    let mut known: Vec<Sha> = had.into_iter().flatten().cloned().collect();
    known.sort();
    known.dedup();
    Some(Keep { project: c.project.clone(), run: c.run, known })
}

/// Where a seat's clone stands beside the newest commit of the builder's that it was given.
pub(super) fn given_line(state: &State, a: &Agent, c: &Container) -> String {
    let card = state.cards.get(&c.card).filter(|k| owns(k) && a.key != builder(&k.id));
    match (card.and_then(|k| k.branch.as_ref()), &c.stands, &c.given) {
        (Some(branch), Some(stands), Some(given)) if stands != given => format!(
            "\n\nYour clone was made at {stands}. The builder's last captured commit, {given}, is in it as \
             `origin/{branch}`; your own files weren't moved.\n"
        ),
        _ => String::new(),
    }
}

//! The container that verifies a standalone review's candidate, or a full card's that its builder's clone never had: made
//! for that candidate alone, with a clone at its commit and no seat, login or turn. It goes once the candidate's checks and
//! suite are over, whatever became of them.

use mork_types::card::{Candidate, Card, Landing, Mode};
use mork_types::config::Config;
use mork_types::container::{Container, Phase};
use mork_types::review::{Contents, Verdict};
use mork_types::work::{FinalRun, Made, Purpose};
use mork_types::{AgentKey, CardId, Sha};
use serde_json::json;

use super::clones::{Work, busy, owns, pending};
use super::{Want, is_up, put, runs};
use crate::decide::{Ctx, Intent};
use crate::post::Poster;
use crate::queue::candidates::current;
use crate::queue::order::candidate;
use crate::reviews::gate;
use crate::state::{Change, State};

const NAME: &str = "verify";

/// Whether the project's commands for the card run in a verification container: a standalone review's do, and a full
/// card's while its candidate runs apart.
pub fn serves(card: &Card) -> bool {
    owns(card) && (gate::entry(card) || candidate(card).is_some_and(|k| k.apart))
}

/// Whether the candidate just made of a full card runs apart: Mork made its commit on the PR's head, which was approved or
/// which the builder's head lacks. Any other commit that isn't the head only has a moved base for the builder to merge.
pub fn takes(card: &Card, k: &Candidate, made: &Made) -> bool {
    let full = owns(card) && card.mode == Mode::Full;
    full && made.commit.is_some() && made.commit != card.head && (k.approved.is_some() || made.onto_pushed)
}

/// What the card's verification containers are recorded under: no agent has this key.
pub fn key(card: &CardId) -> AgentKey {
    AgentKey::new(format!("{card}/{NAME}"))
}

/// Whether `key` is a verification container's key (`<card>/verify`).
pub fn is_key(key: &str) -> bool {
    key.split_once('/').is_some_and(|(card, name)| !card.is_empty() && name == NAME)
}

fn card_of<'a>(state: &'a State, key: &AgentKey) -> Option<&'a Card> {
    let (card, name) = key.as_str().split_once('/')?;
    state.cards.get(card).filter(|c| name == NAME && serves(c))
}

/// Whether a verification container does the work: a candidate's run, or the clone before it. A full card's run says so
/// itself, since a merge by hand can take its candidate from the card first.
pub fn does(card: &Card, w: &Purpose) -> bool {
    let run = matches!(w, Purpose::TrainRun { apart, .. } if *apart || gate::entry(card));
    owns(card) && (run || clones(w, &card.id))
}

fn clones(w: &Purpose, card: &CardId) -> bool {
    matches!(w, Purpose::SeatClone { agent, .. } if *agent == key(card))
}

fn runs_on(w: &Purpose, card: &CardId, tag: i64) -> bool {
    matches!(w, Purpose::TrainRun { card: c, clone, .. } if c == card && *clone == tag)
}

fn made_for<'a>(state: &'a State, card: &Card, k: &Candidate) -> Option<&'a Container> {
    let of = |c: &&Container| c.card == card.id && c.run == card.run && c.candidate == Some(k.clone);
    state.containers.values().filter(|c| c.phase != Phase::Retiring).find(of)
}

/// The candidate's current verification image ID: its live container's, else the latest run's image once one has run
/// (or the project's image when the candidate was made).
pub(super) fn image<'a>(state: &'a State, card: &'a Card) -> Option<&'a str> {
    let k = candidate(card)?;
    let there = made_for(state, card, k).filter(|c| c.phase != Phase::Gone).and_then(|c| c.image_id.as_deref());
    there.or(k.image.as_deref())
}

// Each candidate that has a run owed, with its card.
fn owed(state: &State) -> impl Iterator<Item = (&Card, &Candidate)> {
    state.owed_work.values().filter_map(|w| {
        let card = w.card().and_then(|c| state.cards.get(c)).filter(|c| serves(c) && c.stage.is_live())?;
        matches!(w, Purpose::TrainRun { .. }).then_some(card).filter(|c| current(c, w)).zip(candidate(card))
    })
}

/// The containers that owed runs wait for.
pub(super) fn wants(state: &State) -> impl Iterator<Item = Want> {
    owed(state).filter_map(|(card, k)| match made_for(state, card, k) {
        None => Some(Want::Name(key(&card.id))),
        Some(c) => (c.phase != Phase::Gone && !is_up(c)).then(|| Want::Ready(c.name.clone())),
    })
}

/// The card and the candidate that a container of this key is to be named for.
pub(super) fn unnamed<'a>(state: &'a State, key: &AgentKey) -> Option<(&'a Card, i64)> {
    let card = card_of(state, key)?;
    let (_, k) = owed(state).find(|(c, _)| c.id == card.id)?;
    made_for(state, card, k).is_none().then_some((card, k.clone))
}

/// Owes each new container its clone.
pub(super) fn owe(p: &mut Poster<'_>) {
    let bare = |c: &&Container| is_up(c) && c.stands.is_none();
    let unmade = owed(p.state).filter(|(card, k)| made_for(p.state, card, k).filter(bare).is_some());
    let unmade: Vec<_> = unmade.filter_map(|(card, k)| Some((card.id.clone(), k.commit.clone()?))).collect();
    for (card, at) in unmade {
        if !pending(p, |w| clones(w, &card)) {
            let purpose = Purpose::SeatClone { agent: key(&card), card, at, round: None };
            p.intent(Intent::StartJob { purpose });
        }
    }
}

/// Where a candidate's run, or the clone before it, is done now.
pub(super) fn work(state: &State, config: &Config, card: &Card, w: &Purpose) -> Work {
    let clone = clones(w, &card.id);
    let Some(k) = candidate(card).filter(|_| clone || current(card, w)) else {
        return Work::Refused("its candidate was given up".into());
    };
    let Some(c) = made_for(state, card, k) else { return Work::Waits };
    if c.phase == Phase::Gone {
        return Work::Refused(format!("Docker no longer has its verification container {}", c.name));
    }
    if let Some(why) = runs::refused(config, card, w) {
        return Work::Refused(why);
    }
    if !is_up(c) || clone != c.stands.is_none() || busy(state, c) { Work::Waits } else { Work::In(c.name.clone()) }
}

/// The candidate's clone was made in its container.
pub(super) fn cloned(p: &mut Poster<'_>, card: &Card, at: &Sha) {
    let there = candidate(card).filter(|k| k.commit.as_ref() == Some(at)).and_then(|k| made_for(p.state, card, k));
    let Some(c) = there.cloned() else { return };
    let data = json!({"name": c.name, "agent": c.agent, "at": at, "given": false});
    p.journal("container.cloned", Some(card.id.as_str()), data);
    put(p, Container { stands: Some(at.clone()), given: Some(at.clone()), ..c });
}

/// Whether the key is a verification container's, whose clone couldn't be made: its candidate's run is held.
pub(super) fn unmade(p: &mut Poster<'_>, key: &AgentKey, words: &str) -> bool {
    let Some(card) = card_of(p.state, key) else { return false };
    if let Some(k) = candidate(card) {
        held(p, &card.id, k.clone, &format!("its clone couldn't be made: {words}"));
    }
    true
}

/// The container can't be used, or couldn't be named: a run of its candidate that isn't under way is held.
pub(super) fn held(p: &mut Poster<'_>, card: &CardId, tag: i64, words: &str) {
    let owed: Vec<Purpose> = p.state.owed_work.values().filter(|w| runs_on(w, card, tag)).cloned().collect();
    for w in &owed {
        crate::decide::jobs::unrun(p, w, words);
    }
    let waits = |c: &Card| c.gates.slot_wait.clone().filter(|w| runs_on(w, card, tag));
    if let Some((mut c, w)) = p.card(card).and_then(|c| waits(&c).map(|w| (c, w))) {
        c.gates.slot_wait = None;
        crate::queue::members::job_failed(p, c, &w, words, false);
    }
}

/// The candidate, or its container, is given up: a clone still owed or being made there is too.
pub(crate) fn given_up(p: &mut Poster<'_>, card: &Card) {
    if !serves(card) {
        return;
    }
    p.intents.retain(|i| !matches!(i, Intent::StartJob { purpose } if clones(purpose, &card.id)));
    let owed: Vec<String> = p.state.owed_work.values().filter(|w| clones(w, &card.id)).map(Purpose::key).collect();
    p.other.extend(owed.into_iter().map(|key| Change::RemoveOwedWork { key }));
    let ending = p.ending.clone();
    let making = p.state.jobs.values().filter(|j| j.settled.is_none() && Some(&j.id) != ending.as_ref());
    let making: Vec<_> = making.filter(|j| j.purpose.as_ref().is_some_and(|w| clones(w, &card.id))).cloned().collect();
    for j in making {
        crate::lifecycle::stops::stop_job(p, j);
    }
}

/// Whether a run of the container's candidate is owed, waits for a slot or is under way.
pub(super) fn needed(p: &Poster<'_>, c: &Container, tag: i64) -> bool {
    let runs = |w: &Purpose| runs_on(w, &c.card, tag);
    let live = p.card(&c.card).filter(|k| k.run == c.run && k.stage.is_live());
    live.is_some_and(|k| k.gates.slot_wait.as_ref().is_some_and(runs) || pending(p, runs))
}

/// Keeps a candidate's image ID aligned with the verification container that ran it; if its suite ran in another image
/// than its checks, earlier check failure output from the previous image no longer stands.
pub(crate) fn image_ran(c: &mut Card, k: &mut Candidate, purpose: &Purpose, run: &FinalRun) {
    let Some(image) = run.image.as_ref().filter(|_| serves(c)) else { return };
    // A full card's are its submitted head's, checked in its builder's container.
    let suite = matches!(purpose, Purpose::TrainRun { test: Some(_), .. });
    if suite && gate::entry(c) && k.image.as_ref() != Some(image) {
        c.checks_output = None;
    }
    k.image = Some(image.clone());
    if let Some(Landing::Test(stored) | Landing::Review(stored)) = c.landing.as_mut() {
        stored.image = Some(image.clone());
    }
}

/// Whether a verification container's candidate has no standing failed-check output, so its caller tests whether a
/// checks pass still stands and rechecks if not.
pub(crate) fn needs_recheck(c: &Card) -> bool {
    serves(c) && c.checks_output.is_none()
}

/// Clears a container review's prior approvals and kept empty changes when a post-suite recheck fails or when checks
/// fail in a different image than the latest passed or failed round weighed, so a new round weighs the check output.
pub(crate) fn clear_approvals(p: &mut Poster<'_>, c: &mut Card, k: &mut Candidate) {
    let recheck = std::mem::take(&mut k.recheck);
    if !serves(c) {
        return;
    }
    let Some(r) = c.review.as_deref_mut() else { return };
    let passed = r.current().rev().find(|round| round.verdict == Some(Verdict::Passed));
    let failed = r.last_read().filter(|round| round.verdict == Some(Verdict::Failed));
    let failed_changed = failed.is_some_and(|round| round.image != k.image);
    if recheck || (failed_changed && k.review_changes.as_ref().is_some_and(Contents::is_empty)) {
        k.review_changes = None;
    }
    if recheck || failed_changed || passed.is_some_and(|round| round.image != k.image) {
        r.approved.retain(|path, _| !k.contents.contains_key(path));
        p.put_card(c.clone());
    }
}

/// Why no review can start in a container project: what it needs would come from the host.
pub(crate) fn startable(project: &str, ctx: Ctx<'_>) -> Result<(), String> {
    let Some(p) = ctx.config.projects.get(project).filter(|p| p.container.is_some()) else { return Ok(()) };
    let copies = "it lists `copy` files, which come from your own checkout and would have to leave it";
    let why = (!p.copy.is_empty()).then(|| copies.to_owned()).or_else(|| runs::unfit(p));
    why.map_or(Ok(()), |why| {
        Err(format!(
            "{project} runs its seats in containers ([projects.{project}.container]), so no review starts there: {why}"
        ))
    })
}

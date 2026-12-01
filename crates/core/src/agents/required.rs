//! A deliverable’s builder must challenge its current plan before the engine offers it.

use std::fmt::Write as _;

use mork_types::AgentKey;
use mork_types::card::{BuilderChallenge, Card, Stage};
use mork_types::config::Config;
use mork_types::reply::{Intent, Outcome, Reply, Role};
use mork_types::state::{Agent, Job, MessageKind, Sender};

use crate::agents::prompt::held::Sections;
use crate::decide::Ctx;
use crate::messages::places::{self, Who};
use crate::post::Poster;
use crate::state::State;

const CHALLENGE: &str = "Challenge the plan";

/// A recap belongs to the current deliverable in the recorded outline.
pub(crate) fn outlined(c: &Card) -> Result<(), String> {
    c.plan
        .as_ref()
        .and_then(|p| p.deliverable())
        .filter(|d| !d.intent.is_empty())
        .map(|_| ())
        .ok_or_else(|| "record the deliverable titles and intents before recapping".into())
}

fn in_cut(c: &Card, a: &Agent) -> bool {
    c.plan.as_ref().is_some_and(|p| p.deliverables.iter().any(|d| Some(d.name.as_str()) == a.deliverable.as_deref()))
}

pub(crate) fn may_run(state: &State, a: &Agent) -> bool {
    if a.role != Role::Builder || a.retiring.is_some() {
        return true;
    }
    crate::memory::seat_card(state, &a.key).is_some_and(|c| {
        in_cut(c, a)
            && (c.stage == Stage::Build
                || (c.stage == Stage::Brief && (a.ran.turns > 0 || waiting(c, &a.key).is_some())))
    })
}

/// Challenges the retained owner, or requests a rated builder for the saved plan.
pub fn challenge(p: &mut Poster<'_>, c: &mut Card, config: &Config) {
    crate::messages::asks::close(p, c.id.as_str(), &[mork_types::ask::AskKind::ApproveBrief]);
    let name = c.plan.as_ref().and_then(|plan| plan.deliverable()).map(|d| d.name.as_str());
    let owner = super::children::builders(p.state, c).find(|a| a.deliverable.as_deref() == name);
    if let Some(who) = owner.and_then(|a| places::who_of(p.state, &a.key)) {
        challenge_builder(p, c, &who, config);
    } else {
        let text = format!(
            "The standalone plan for {} is saved. Rate and spawn its builder with `spawn --deliverable` to challenge this plan.",
            name.unwrap_or_default()
        );
        let target = crate::messages::requests::agent_of(&c.id, Role::Foreman);
        crate::messages::requests::ask_agent(p, &c.id, Role::Foreman, "Seat the deliverable’s builder", &text);
        p.wake(&target, &Sender::Engine);
    }
}

pub(super) fn challenge_builder(p: &mut Poster<'_>, c: &mut Card, who: &Who, config: &Config) {
    let mut current = BuilderChallenge::default();
    let deliverable = c.plan.as_ref().and_then(|plan| plan.deliverable()).map(|d| d.name.as_str()).unwrap_or_default();
    let name = who.key.as_str().rsplit('/').next();
    let link = crate::lifecycle::mock::link(c, config)
        .filter(|_| crate::lifecycle::mock::briefing(c))
        .map_or(String::new(), |link| format!(" The plan includes the mock at {link}."));
    let text = format!(
        "Challenge the plan for {deliverable} against the checkout. Send objections to the foreman in one request. End `working`.{link}"
    );
    let seq = p.post(who.place.as_str(), Sender::Engine, name, MessageKind::Request, CHALLENGE, &text);
    current.pending.insert(who.key.clone(), seq);
    p.wake(who, &Sender::Engine);
    p.journal("challenge.asked", Some(c.id.as_str()), serde_json::json!({"pending": current.pending}));
    c.builder_challenge = Some(current);
}

pub(crate) fn waiting(c: &Card, key: &AgentKey) -> Option<u64> {
    c.builder_challenge.as_ref()?.pending.get(key).copied()
}

pub(crate) fn waiting_on(state: &State, a: &Agent) -> Option<u64> {
    waiting(crate::memory::seat_card(state, &a.key)?, &a.key)
}

pub(crate) fn bound(c: &Card, key: &AgentKey, job: &Job) -> Option<u64> {
    waiting(c, key).filter(|seq| job.seen.is_some_and(|seen| *seq < seen))
}

/// Records a builder's DM for its foreman, withheld while its recap still has answers outstanding.
pub(crate) fn posted(p: &mut Poster<'_>, sender: &Sender, target: &Who, seq: u64, intent: Option<Intent>) -> bool {
    let Sender::Agent(key) = sender else { return false };
    if target.role == Role::Builder && intent == Some(Intent::Response) {
        super::checkout::answer(p, key, target, seq);
    }
    let Some(a) = p.agent(key).filter(|a| a.role == Role::Builder && a.parent.as_ref() == Some(&target.key)) else {
        return false;
    };
    let job = p.state.jobs.values().find(|j| j.owner == a.key && j.purpose.is_none() && j.settled.is_none());
    let card = places::card_of(p.state, &a.place).and_then(|id| p.card(&id));
    if let Some(request) = job.and_then(|j| j.challenge_request) {
        if let Some(mut c) = card
            && waiting(&c, &a.key) == Some(request)
            && let Some(challenge) = c.builder_challenge.as_mut()
        {
            if intent == Some(Intent::Request) {
                challenge.objections.push(seq);
            } else {
                challenge.news.push(seq);
            }
            p.put_card(c);
        }
    } else if !card
        .zip(job)
        .is_some_and(|(c, job)| super::checkout::hold_delivery(p, c, job, seq, false, intent == Some(Intent::Request)))
        && super::children::builder_news(p, target, [seq])
    {
        p.wake(target, &Sender::Engine);
    }
    true
}

/// Settles the challenge reply bound to the builder turn. A stale answer leaves the new recap alone.
pub fn replied(p: &mut Poster<'_>, c: &mut Card, who: &Who, r: &Reply, job: &Job, ctx: Ctx<'_>) -> bool {
    let Some(request) = job.challenge_request else { return false };
    if waiting(c, &who.key) != Some(request) {
        return true;
    }
    if r.outcome != Outcome::Working || r.hand.ask || r.hand.color == mork_types::ask::Color::Red {
        return false;
    }
    let Some(challenge) = c.builder_challenge.as_mut() else { return false };
    challenge.pending.remove(&who.key);
    p.journal("challenge.answered", Some(c.id.as_str()), serde_json::json!({"seq": request}));
    if challenge.pending.is_empty()
        && let Some(challenge) = c.builder_challenge.take()
    {
        let objected = !challenge.objections.is_empty();
        if let Ok(target) = places::card_agent(p.state, &c.id, Role::Foreman)
            && super::children::builder_news(p, &target, challenge.news.into_iter().chain(challenge.objections))
            && objected
        {
            p.wake(&target, &Sender::Engine);
        }
        if !objected {
            crate::lifecycle::brief::offer(p, c, ctx, c.recaps.last().copied());
        }
    }
    true
}

pub(crate) fn section(state: &State, a: &Agent, (s, plan): (&mut Sections<'_>, bool), out: &mut String) {
    if a.role != Role::Builder {
        return;
    }
    let Some(c) = crate::memory::seat_card(state, &a.key) else { return };
    let _ = writeln!(out, "\nYour deliverable is {}.", a.deliverable.as_deref().unwrap_or_default());
    if !plan || c.stage != Stage::Brief || waiting(c, &a.key).is_none() {
        return;
    }
    let Some(draft) = c.draft.as_deref() else { return };
    let old = s.holds("plan");
    s.stage("plan", draft);
    match old {
        None => {
            let _ = writeln!(out, "\n## The challenge\n\n{draft}");
        }
        Some(old) if old != draft => {
            let diff = crate::maintenance::material::diff(old, draft);
            let _ = writeln!(out, "\n## The challenge\n\nChanges to the plan:\n\n{diff}");
        }
        _ => {}
    }
}

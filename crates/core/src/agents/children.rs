//! Child seats report to the parent that tasked them (fac-94, fac-95).

use mork_types::ask::Color;
use mork_types::card::{Card, Mode, Stage};
use mork_types::reply::{Intent, Outcome, Reply, Role};
use mork_types::state::{Agent, Job, MessageKind, Owed, Sender};
use mork_types::{AgentKey, CardId, PlaceId, SeatName};

use crate::decide::Ctx;
use crate::messages::places::{self, Who};
use crate::post::Poster;
use crate::state::State;

mod spawn;
pub(crate) use spawn::spawn;

const ROLES: [Role; 2] = [Role::Researcher, Role::Reviewer];

/// The role a child's name says (`reviewer-2`, `researcher-1`), if it is one.
pub fn role_of(name: &str) -> Option<Role> {
    let (role, n) = name.rsplit_once('-')?;
    ROLES.into_iter().find(|r| r.as_str() == role).filter(|_| numbered(n))
}

/// Whether a name is a child's: one of a role this build has, or a retired mocker's, builder's or baseline seat's,
/// whose DMs stay as history (fac-591, fac-916).
pub fn child_name(name: &str) -> bool {
    role_of(name).is_some()
        || ["mocker-", "builder-", "baseline-"].iter().any(|p| name.strip_prefix(p).is_some_and(numbered))
}

fn numbered(n: &str) -> bool {
    !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()) && !n.starts_with('0')
}

/// A card's child by its name, once spawned.
pub fn named(state: &State, card: &CardId, name: &str) -> Option<Who> {
    role_of(name)?;
    let a = state.agents.get(format!("{card}/{name}").as_str()).filter(|a| is_child(a))?;
    places::who_of(state, &a.key)
}

/// A card's children, grouped by role in lifecycle order (researcher, reviewer), then by number.
pub fn of_card(state: &State, card: &CardId) -> Vec<Who> {
    let mut kids: Vec<Who> = state
        .agents
        .values()
        .filter(|a| is_child(a) && places::card_of(state, &a.place).as_ref() == Some(card) && number(&a.key).is_some())
        .filter_map(|a| places::who_of(state, &a.key))
        .collect();
    kids.sort_by(|a, b| key_order(&a.key).cmp(&key_order(&b.key)));
    kids
}

fn role_order(role: Role) -> usize {
    ROLES.iter().take_while(|r| **r != role).count()
}

/// Sorts child seat keys in lifecycle role order (researcher, reviewer), then by numeric suffix.
pub(crate) fn sort_keys(keys: &mut Vec<AgentKey>) {
    keys.sort_by(|a, b| key_order(a).cmp(&key_order(b)));
    keys.dedup();
}

fn key_order(key: &AgentKey) -> (usize, u32, &str) {
    let name = key.as_str().rsplit_once('/').map_or(key.as_str(), |(_, n)| n);
    let role = role_of(name).map_or(ROLES.len(), role_order);
    (role, number(key).unwrap_or(u32::MAX), key.as_str())
}

/// Whether an agent is a numbered child of its card's seat.
pub fn is_child(a: &Agent) -> bool {
    a.parent.is_some() && ROLES.contains(&a.role)
}

fn number(key: &AgentKey) -> Option<u32> {
    key.as_str().rsplit_once('-')?.1.parse().ok()
}

// The next free name in a role: one more than the last spawned, or than a finding's raiser, gone or not, never
// reused: a finding is verified by its own raiser alone (fac-111), and a DM's first task is its reviewer's topic.
fn next_name(state: &State, card: &Card, role: Role) -> String {
    let id = &card.id;
    let prefix = format!("{}-", role.as_str());
    let owners = format!("{id}/{prefix}");
    let review = state.cards.get(id).and_then(|c| c.review.as_deref());
    let raised = review.into_iter().flat_map(|r| r.raised.iter().map(|x| &x.by));
    let written = review.into_iter().flat_map(|r| r.registry.entries.iter().map(|e| &e.by));
    let raisers = raised.chain(written).filter_map(|by| by.strip_prefix(&prefix)?.parse().ok());
    let running = state.jobs.values().filter(|j| j.settled.is_none() && j.owner.as_str().starts_with(&owners));
    // A child’s first task still reserves its DM for this run; a reviewer's, whose
    // topic is its DM's first task and whose history spans a review card's runs, for good.
    let run = role == Role::Researcher;
    let research = state
        .messages
        .iter()
        .rev()
        .take_while(|m| role == Role::Reviewer || (run && m.seq >= card.first_seq))
        .filter_map(|m| m.place.as_str().strip_prefix(&owners)?.strip_suffix("/dm")?.parse().ok());
    let last = state
        .agents
        .values()
        .filter(|a| is_child(a) && a.role == role && a.key.as_str().starts_with(&owners))
        .filter_map(|a| number(&a.key))
        .chain(running.filter_map(|j| number(&j.owner)))
        .chain(raisers)
        .chain(research)
        .max()
        .unwrap_or(0);
    format!("{prefix}{}", last + 1)
}

// Reviewers need a review card.
pub(super) fn spawnable(card: &Card, role: Role) -> Result<(), String> {
    let id = &card.id;
    if !card.stage.is_live() {
        return Err(format!("{id} isn't live"));
    }
    match role {
        Role::Researcher => Ok(()),
        Role::Reviewer if card.mode == Mode::Review => Ok(()),
        Role::Reviewer => Err(format!(
            "{id} is a {} card: only a review card's foreman spawns reviewers",
            crate::lifecycle::facts::mode_word(card.mode)
        )),
        Role::Builder | Role::Foreman => {
            Err(format!("a card's seat spawns a researcher or a reviewer, not a {}", role.as_str()))
        }
    }
}

/// A card's new child, reading its run's news from its own DM on.
pub(crate) fn child(state: &State, c: &Card, role: Role) -> (Who, Agent) {
    let name = next_name(state, c, role);
    let place = PlaceId::new(format!("{}/{name}/dm", c.id));
    let key = AgentKey::new(format!("{}/{name}", c.id));
    let who = Who { key, seat: SeatName::new(role.as_str()), role, place };
    let mut agent = crate::post::new_agent(&who);
    agent.parent = Some(crate::messages::requests::agent_of(&c.id, places::primary_role(c.mode)).key);
    agent.seen = c.first_seq;
    (who, agent)
}

/// Gives a child a task in its DM, as a request that wakes it.
pub(crate) fn task(p: &mut Poster<'_>, who: &Who, from: &Sender, text: &str) {
    let name = who.key.as_str().rsplit('/').next().unwrap_or_default().to_owned();
    p.post(who.place.as_str(), from.clone(), Some(&name), MessageKind::Request, "", text);
    if let Some(m) = p.last_message() {
        m.intent = Some(Intent::Request);
    }
    p.wake(who, from);
}

const EMPTY_REVIEW: &str = "your review-fail has empty findings. Put each blocking finding in `findings`, or repeat `review-fail` with empty `findings` to confirm the failure";
const NO_FOLDERS: &str = "your review-fail brings no finding. Write each blocking one as a folder under `.git/mork/findings/new/`, or repeat `review-fail` to confirm the failure";

/// Why a reviewer's failure with no findings goes back once. In a clone of its own, one given for a round that is over
/// doesn't: the folders it wrote stay there, uncounted.
pub(super) fn unconfirmed(p: &Poster<'_>, a: &Agent, (who, job): (&Who, &Job), r: &Reply) -> Option<&'static str> {
    let asked = a.role == Role::Reviewer
        && r.outcome == Outcome::ReviewFail
        && r.findings.is_empty()
        && (job.corrects.is_none() || job.corrects != a.confirm_empty_review);
    if !asked || !crate::container::clones::has(p.state, a) {
        return asked.then_some(EMPTY_REVIEW);
    }
    job_round(p, who, job).map(|_| NO_FOLDERS)
}

/// Reports a child's finished, blocked, asking or red reply to its parent's live turn or wakes it in the parent's
/// room. Nothing submits the card, decides a review or asks the operator (fac-94, decision 1; fac-95; fac-99).
pub fn replied(p: &mut Poster<'_>, card: &Card, who: &Who, r: &Reply, job: &Job) -> bool {
    let Some(a) = p.agent(&who.key).filter(is_child) else { return false };
    let Some(parent) = a.parent.clone() else { return false };
    if a.retiring.as_ref().is_some_and(|r| r.remove) && who.role == Role::Researcher {
        return true;
    }
    let finished = matches!(r.outcome, Outcome::Built | Outcome::Reported | Outcome::ReviewPass | Outcome::ReviewFail);
    // A reviewer's verdict with `ask` false counts as a completion even with a red hand (fac-358).
    let verdict = matches!(r.outcome, Outcome::ReviewPass | Outcome::ReviewFail) && !r.hand.ask;
    let asks = r.hand.ask || (r.hand.color == Color::Red && !verdict);
    let done = match r.outcome {
        Outcome::Built | Outcome::Reported => "finished its task",
        Outcome::ReviewPass => "passed its topic",
        Outcome::ReviewFail => "failed its topic",
        Outcome::Blocked => "is blocked",
        Outcome::Working | Outcome::BriefReady | Outcome::ReportReady if asks => "is at its task",
        Outcome::Working | Outcome::BriefReady | Outcome::ReportReady => return true,
    };
    let Some(recipient) = places::who_of(p.state, &parent) else { return true };
    let name = who.key.as_str().rsplit('/').next().unwrap_or_default().to_owned();
    let round = reported_round(card, job).filter(|_| who.role == Role::Reviewer);
    if let Some(n) = round.filter(|_| matches!(r.outcome, Outcome::ReviewPass | Outcome::ReviewFail)) {
        crate::reviews::history::record(p, &card.id, n, &name, r);
    }
    let text = report_text(&name, done, r);
    let from = Sender::Agent(who.key.clone());
    let place = recipient.place.as_str();
    let seq = p.post(place, from.clone(), Some(recipient.role.as_str()), MessageKind::Request, "", &text);
    // A question, or what a blocked child needs, wants the foreman's answer; a plain report, none.
    let intent = if asks || r.outcome == Outcome::Blocked { Intent::Request } else { Intent::Response };
    if let Some(m) = p.last_message() {
        m.intent = Some(intent);
        m.images = r.hand.images.clone();
    }
    let completion = finished && !asks;
    // The folders of its findings reach the foreman's clone only as a turn starts, so its report starts one.
    let waits = completion && who.role == Role::Reviewer && crate::container::rounds::reviews(card);
    // A turn that outlived its round's end still answers for it: the room keeps that verdict, which wakes nobody.
    if let Some(n) = late_verdict(card, who, r, job) {
        crate::reviews::retire::mark_last(p, n);
        return true;
    }
    if !(completion && who.role == Role::Reviewer && after_pr_verdict(card))
        && (waits || !p.deliver_report(&recipient, &who.key, seq))
        && !(completion && round.is_some_and(|n| round_has_verdict(card, n)))
    {
        wake_for_child(p, &recipient, &from, round, completion);
    }
    true
}

/// The superseded round a reviewer's verdict was given for, when it asks nothing.
pub(crate) fn late_verdict(card: &Card, who: &Who, r: &Reply, job: &Job) -> Option<u32> {
    let verdict = matches!(r.outcome, Outcome::ReviewPass | Outcome::ReviewFail) && !r.hand.ask;
    crate::reviews::retire::given_superseded(card, job).filter(|_| verdict && who.role == Role::Reviewer)
}

// Reviewers can be asked to correct a PR reply while its verdict's comments are still settling.
fn after_pr_verdict(card: &Card) -> bool {
    card.pr.is_some()
        && card.review.as_ref().is_some_and(|r| {
            r.pending().is_none() && r.finished.as_ref().is_some_and(|f| card.head.as_ref() == Some(&f.head))
        })
}

/// Wakes a refused child's parent with the refusal and the child's next choice or why it stayed.
pub(super) fn refused(p: &mut Poster<'_>, a: &mut Agent, cli: mork_types::config::Cli, words: &str, ctx: Ctx<'_>) {
    let stays = super::choice::after_refusal(p, a, cli, ctx).err();
    let Some(recipient) = a.parent.as_ref().and_then(|k| places::who_of(p.state, k)) else { return };
    let name = a.key.as_str().rsplit('/').next().unwrap_or_default();
    let cli = super::models::cli_name(cli);
    let first = words.lines().next().unwrap_or("").trim();
    let mut text = format!("{name} was refused by {cli}'s content policy");
    if !first.is_empty() {
        text.push_str(": ");
        text.push_str(first);
    }
    if !text.ends_with(['.', '!', '?']) {
        text.push('.');
    }
    let next = match stays {
        Some(why) => why,
        None => super::models::next(ctx.config, a, super::models::standing(p.state, a)).map_or_else(
            || "No other CLI is open.".into(),
            |c| format!("Its next turn runs on {} {} {}.", super::models::cli_name(c.cli), c.model, c.effort.as_str()),
        ),
    };
    text.push_str(&format!(" {next} Message it to retry it."));
    let from = Sender::Agent(a.key.clone());
    let seq =
        p.post(recipient.place.as_str(), from.clone(), Some(recipient.role.as_str()), MessageKind::Request, "", &text);
    if let Some(m) = p.last_message() {
        m.intent = Some(Intent::Request);
    }
    if !p.deliver_report(&recipient, &a.key, seq) {
        p.wake(&recipient, &from);
    }
}

pub(super) fn wake_for_child(p: &mut Poster<'_>, target: &Who, from: &Sender, round: Option<u32>, completion: bool) {
    if !completion {
        p.wake(target, from);
    } else if !super::held::hold(p, target, round) {
        p.wake_for_report(target, from, round);
    }
}

fn report_text(name: &str, done: &str, r: &Reply) -> String {
    let mut text = format!("{name} {done}: {}", r.hand.headline);
    if !r.hand.ask && !r.hand.message.is_empty() {
        text.push_str(&format!("\n\n{}", r.hand.message));
    }
    // Its parent answers the question or carries it to the orchestrator, so it travels whole.
    if r.hand.ask {
        text.push_str(&format!("\n\nIt asks: {}", r.hand.ask_words().trim()));
    }
    if !r.findings.is_empty() {
        text.push_str(&format!(
            "\n\nIts findings ({}):\n\n{}",
            r.findings.len(),
            crate::lifecycle::fixes::listed(&r.findings)
        ));
    }
    text
}

/// Releases the room seat's brief researchers on approval.
pub(crate) fn release_researchers(p: &mut Poster<'_>, holder: &AgentKey, config: &mork_types::config::Config) {
    for a in p.state.agents.values().filter(|a| a.role == Role::Researcher && a.parent.as_ref() == Some(holder)) {
        super::closing::retire(p, &a.key, true, config);
    }
}

/// The round `who`'s turn was given when it is a reviewer's and still the one under way (fac-325).
pub(super) fn job_round(p: &Poster<'_>, who: &Who, job: &Job) -> Option<u32> {
    let card = places::card_of(p.state, &who.place).and_then(|c| p.card(&c))?;
    reported_round(&card, job).filter(|_| who.role == Role::Reviewer)
}

/// The round a review seat's turn was given, when it is still the one under way: the latest asked before the news
/// the turn read, on the commit it was asked about. Any doubt is none, an ordinary wake.
pub(crate) fn reported_round(card: &Card, job: &Job) -> Option<u32> {
    let given = crate::reviews::retire::given(card, job)?;
    card.review.as_ref()?.pending().filter(|o| o.n == given.n).map(|o| o.n)
}

pub(super) fn round_has_verdict(card: &Card, n: u32) -> bool {
    card.review.as_ref().is_some_and(|r| r.rounds.iter().any(|x| x.n == n && x.has_verdict()))
}

/// Whether the wake `a` is owed was only reviewer reports of a round that now has its verdict (fac-277): it
/// is dropped then, the reports staying in history.
pub(super) fn covered_by_verdict(p: &Poster<'_>, a: &mut Agent) -> bool {
    let Some(n) = a.report_round else { return false };
    let card = crate::messages::places::card_of(p.state, &a.place).and_then(|c| p.card(&c));
    let closed = card.is_some_and(|c| round_has_verdict(&c, n));
    if !closed {
        return false;
    }
    drop_wake(a);
    true
}

/// A report card's foreman's accepted `report-ready` drops the wake only its children's completion reports
/// caused (fac-314): they stay in history.
pub(super) fn report_submitted(p: &Poster<'_>, a: &mut Agent) -> bool {
    let card = crate::messages::places::card_of(p.state, &a.place).and_then(|c| p.card(&c));
    if !a.completion_wake || a.role != Role::Foreman || !card.is_some_and(|c| c.stage == Stage::Report) {
        return false;
    }
    drop_wake(a);
    true
}

/// An accepted `built` drops the wake only the engine's "Build it" request caused (fac-328), the card still at
/// build while it bundles: the request stays in history. Only an accepted one sets `built_pending`.
pub(super) fn build_answered(p: &Poster<'_>, a: &mut Agent) -> bool {
    let card = crate::messages::places::card_of(p.state, &a.place).and_then(|c| p.card(&c));
    if !a.build_wake || !card.is_some_and(|c| c.gates.built_pending) {
        return false;
    }
    drop_wake(a);
    true
}

/// The same wake is dropped once the card has left build (fac-328): `Poster::finish` asks of each agent of a card
/// a decision moved out of it.
pub fn build_left(a: &mut Agent) -> bool {
    if !a.build_wake {
        return false;
    }
    drop_wake(a);
    true
}

pub(crate) fn drop_wake(a: &mut Agent) {
    // Held reports merged into this wake are dropped with it; ones still held for children at work stay (fac-528).
    if a.held_reports.is_some_and(|h| h.waking) {
        a.held_reports = None;
    }
    a.report_round = None;
    a.completion_wake = false;
    a.build_wake = false;
    if matches!(a.owed, Some(Owed::Wake)) {
        a.owed = None;
    }
    a.wake_after = false;
}

/// What a child's new session is told of its foreman and its folder.
pub(super) fn line(state: &State, a: &Agent) -> Option<String> {
    let parent = a.parent.as_ref().filter(|_| is_child(a))?;
    let card = parent.as_str().split('/').next().unwrap_or_default();
    let room = format!("{card}'s room");
    let (ends, folder) = match a.role {
        Role::Researcher if crate::container::clones::has(state, a) => (
            "`reported` or `blocked`",
            "You work in a clone of the card's of your own; nothing you write there reaches any other seat's."
                .to_owned(),
        ),
        Role::Researcher => (
            "`reported` or `blocked`",
            "You work in a folder of your own; the card's clone, at `$MORK_CLONE`, is yours to read, never to write."
                .to_owned(),
        ),
        Role::Reviewer if crate::container::clones::has(state, a) => (
            "`review-pass`, `review-fail` or `blocked`",
            format!(
                "You review in a clone of your own, at the commit under review: run what you need there. No other seat sees it. Write each finding under `.git/mork/findings/new/<name>/`, any short name, and leave your reply's `findings` empty: Mork takes the folders with your verdict, numbers them and gives them to your foreman. From then on each is under `.git/mork/findings/existing/<n>/`, <n> its number, and you alone revise it there. One of yours that was settled and came back is a new folder. {}",
                crate::reviews::registry::WRITE
            ),
        ),
        Role::Reviewer => (
            "`review-pass`, `review-fail` or `blocked`",
            format!(
                "You review in the card's clone, at the commit under review, beside its other reviewers: run what you need there, and change no tracked file. Save each executable proof there under `.git/mork/proofs/`, named by its finding, and keep that path out of the finding's proof text; your foreman puts the ones it keeps into the round's folder there, and you rerun an earlier round's from its own `round-<n>/` folder. {}",
                crate::reviews::verdict::PROOF_RULE
            ),
        ),
        Role::Builder | Role::Foreman => return None,
    };
    Some(format!(
        "You work for `{parent}` alone: your {ends} reports to it, in {room}, and submits nothing. It gives you later tasks here, by your name. {folder}"
    ))
}

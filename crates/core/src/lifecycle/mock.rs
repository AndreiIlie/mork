//! A visual card's builder makes its mock in the spec conversation, and the plan's approve ends it; the operator's
//! reopen after it is a step of its own (fac-499, fac-591, fac-633, fac-636, fac-916).

use mork_types::CardId;
use mork_types::ask::{AskKind, Color};
use mork_types::card::{Card, MockStep, Mode, Stage};
use mork_types::config::Config;
use mork_types::reply::{Outcome, Reply, Role};
use mork_types::state::{Agent, Job, MessageKind, Owed, Sender};
use serde_json::json;

use crate::agents::prompt::held::{self, Sections};
use crate::decide::{Ctx, Decision};
use crate::messages::asks::{self, Raise};
use crate::messages::places::Who;
use crate::post::Poster;
use crate::state::State;

/// The mock's folder in the card's clone: untracked, never committed, kept aside while the clone is gone.
pub const FOLDER: &str = ".git/mork-mock";
/// The mock host's output, in the clone where git doesn't see it.
pub const LOG: &str = ".git/mork-mock-host/host.log";
/// The host's own files, its Vite configuration and cache, beside the mock and apart from it.
pub const HOST: &str = ".git/mork-mock-host";
/// The engine's request to the builder to make the mock: an offer counts only from a turn that read the latest.
pub(super) const HEADLINE: &str = "Mock the approved plan";

/// Whether a card's mock is open at build: the operator's reopen.
pub fn open(c: &Card) -> bool {
    c.stage == Stage::Build && c.mock.is_some_and(|m| m.step == MockStep::Open)
}

/// Whether the card's mock is open at brief (fac-636).
pub fn briefing(c: &Card) -> bool {
    c.stage == Stage::Brief && c.mock.is_some_and(|m| m.step == MockStep::Open)
}

/// Whether its builder writes the card's mock: open at brief beside the plan, or at build on a reopen.
pub fn writes(c: &Card) -> bool {
    open(c) || briefing(c)
}

/// Build seats wait for the reopened mock to be approved.
pub fn holds(state: &State, a: &Agent) -> bool {
    a.role == Role::Builder
        && crate::messages::places::card_of(state, &a.place)
            .and_then(|id| state.cards.get(&id))
            .is_some_and(|c| open(c) && a.place.as_str() != c.id.as_str())
}

fn offered(c: &Card) -> bool {
    open(c) && c.mock.is_some_and(|m| m.offered)
}

/// Withdraws the open mock's offer when its holder starts a turn.
pub(crate) fn starting(p: &mut Poster<'_>, a: &Agent) {
    let card = crate::messages::places::card_of(p.state, &a.place).and_then(|id| p.card(&id));
    let Some(mut c) = card.filter(|c| offered(c) && a.role == Role::Builder && a.place.as_str() == c.id.as_str())
    else {
        return;
    };
    if let Some(m) = c.mock.as_mut() {
        m.offered = false;
    }
    for ask in asks::open_of_card(p, c.id.as_str()).into_iter().filter(|a| a.kind == AskKind::Mock) {
        asks::close_one(p, &ask.id);
    }
    p.put_card(c);
}

/// The mock's link, while a Vite host is set and the card has its port.
pub(crate) fn link(c: &Card, config: &Config) -> Option<String> {
    port(c, config).map(|port| super::preview::url(&c.id, port))
}

fn port(c: &Card, config: &Config) -> Option<u16> {
    config.mork.vite.as_ref()?;
    c.mock?.port
}

/// Every live card whose mock host should run, with its port: from its step's opening until the card
/// ends, unless visual mode turned off skipped it.
pub fn wanted(state: &State) -> Vec<(mork_types::CardId, u16)> {
    let live = state.cards.values().filter(|c| c.stage.is_live() && c.mode == Mode::Full);
    let kept = live.filter_map(|c| c.mock.filter(|m| m.step != MockStep::Skipped).map(|m| (c, m)));
    kept.filter_map(|(c, m)| Some((c.id.clone(), m.port?))).collect()
}

/// Moves a live mock after a bind collision, retaining its step and any outstanding approval.
pub(crate) fn collided(state: &State, id: &CardId, failed: u16, ctx: Ctx<'_>) -> Decision {
    if ctx.config.mork.vite.is_none() {
        return Decision::default();
    }
    let Some(mut c) = state.cards.get(id).filter(|c| c.stage.is_live() && c.mode == Mode::Full).cloned() else {
        return Decision::default();
    };
    let Some(m) = c.mock.as_mut().filter(|m| m.step != MockStep::Skipped && m.port == Some(failed)) else {
        return Decision::default();
    };
    let mut p = Poster::for_ctx(state, ctx);
    // The failed port is still reserved by the old card while the replacement is selected.
    m.port = super::start::port(&p, ctx);
    let replacement = m.port;
    let current = link(&c, ctx.config);
    let old = super::preview::url(&c.id, failed);
    refresh_draft(&mut c, &old, current.as_deref());
    refresh_approval(&mut p, &c, ctx.config);
    p.put_card(c);
    let (headline, text) = match current {
        Some(url) => ("Mock moved", format!("The mock could not bind port {failed}. Its new link is {url}")),
        None => (
            "Mock unavailable",
            format!("The mock could not bind port {failed}, and no port in the configured range is available."),
        ),
    };
    p.post(id.as_str(), Sender::Engine, None, MessageKind::Update, headline, &text);
    p.journal("mock.port_changed", Some(id.as_str()), json!({"from": failed, "port": replacement}));
    let mut d = Decision::default();
    p.finish(&mut d);
    d
}

fn refresh_draft(c: &mut Card, old: &str, current: Option<&str>) {
    let at_brief = briefing(c);
    let Some(draft) = c.draft.as_mut() else { return };
    let replacement = current.unwrap_or("mock unavailable");
    *draft = draft.replace(old, replacement);
    if at_brief && let Some(sketch) = &mut c.sketch {
        for line in sketch.changes.iter_mut().chain(&mut sketch.code_shape) {
            *line = line.replace(old, replacement);
        }
    }
}

fn refresh_approval(p: &mut Poster<'_>, c: &Card, config: &Config) {
    let open = asks::open_of_card(p, c.id.as_str());
    for mut ask in open.into_iter().filter(|a| matches!(a.kind, AskKind::ApproveBrief | AskKind::Mock)) {
        ask.text = if ask.kind == AskKind::ApproveBrief {
            super::brief::approve_words(c, config)
        } else {
            approval_text(c, config)
        };
        p.put_ask(ask);
    }
}

const OFFER: &str = "When the mock is ready, offer it with its link in your hand's message, asking nothing, and end `brief-ready`: that raises a mock ask in the card's room with an approve button, the operator's alone. Every turn of yours takes the offer down and closes the ask; approve is refused until you offer again. Your next clear `brief-ready` raises a new ask and notifies the operator again, unless a message to you was left unread: that message already owes you another turn. While the mock is open his words in the card's room reach you: change the mock and record each change he asks for as a decision on the card. Edit no tracked repository files and do not submit `built` while the mock is open. The plan is never recapped again. His approve ends the mock and asks you to continue the build, with no final recap.";

pub(super) fn request(c: &Card, config: &Config) -> String {
    let id = &c.id;
    let served = served(c, config);
    format!(
        "The operator reopened {id}'s approved mock: change it as he asks in the card's room. The build waits for the mock's approve, and `built` is refused until then. Make the mock in your clone's `{FOLDER}/` (untracked, never committed), {served}. Keep any mock already there, an earlier run's included, and change it to the approved plan. Changes to the mock must follow the project's own written rules for its look. {OFFER}"
    )
}

/// Where the mock is served, or that nothing serves it and the seat raises that in its flagged hand message.
pub(super) fn served(c: &Card, config: &Config) -> String {
    match (link(c, config), config.mork.vite.is_some()) {
        (Some(link), _) => format!(
            "which the engine serves with Vite at {link}, its `index.html` first, the clone readable so it can import the project's SASS and files; its output in `{LOG}`"
        ),
        (None, true) => "but no port of Mork's range was free for its host, so nothing serves it: raise that in your flagged hand message".to_owned(),
        (None, false) => "but Mork has no Vite host set (mork.toml's `[mork] vite`), so nothing serves it: raise that in your flagged hand message".to_owned(),
    }
}

/// `approve` of a card in its mock step, past the buzz: the operator's approval of its offered mock.
pub(super) fn approve(state: &State, c: Card, ctx: Ctx<'_>) -> Decision {
    let mut p = Poster::for_ctx(state, ctx);
    let id = c.id.clone();
    if !offered(&c) {
        return Decision::refused(format!(
            "{id}'s mock waits for no approval yet: its builder offers it with its link, asking nothing"
        ));
    }
    end(&mut p, c, MockStep::Approved);
    let mut d = Decision::ok(json!({"approve": {"card": id.as_str()}}));
    p.finish(&mut d);
    d
}

/// Ends a reopened mock at build with approval or visual mode off, and asks the builder to continue the build.
pub(super) fn end(p: &mut Poster<'_>, mut c: Card, step: MockStep) {
    let id = c.id.clone();
    if let Some(m) = c.mock.as_mut() {
        m.step = step;
        m.offered = false;
    }
    c.draft = None;
    p.put_card(c.clone());
    for ask in asks::open_of_card(p, id.as_str()).into_iter().filter(|a| a.kind == AskKind::Mock) {
        asks::close_one(p, &ask.id);
    }
    p.journal("mock.ended", Some(id.as_str()), json!({"step": step}));
    let notes = c.mock.and_then(|m| m.reopened).unwrap_or(0);
    super::reopen::continued(p, c, notes, super::reopen::Back::Mock);
}

/// Takes the builder's clear mock offer, withholding one with unread messages: whether its reply offered.
pub(super) fn replied(p: &mut Poster<'_>, c: &Card, who: &Who, r: &Reply, job: &Job, config: &Config) -> bool {
    if !clear_offer(p, c, who, r, job) {
        return false;
    }
    // A missed message already owes another turn.
    if unread(p, who, job) {
        return true;
    }
    let first = !offered(c);
    let text = approval_text(c, config);
    let mut c = c.clone();
    c.draft = Some(r.hand.message.clone());
    if let Some(m) = c.mock.as_mut() {
        m.offered = true;
    }
    p.put_card(c);
    if let Some(mut a) = p.agent(&who.key) {
        held::wrote(&mut a, job, "offer", r.hand.message.trim());
        p.put_agent(a);
    }
    if first {
        let mut raise = Raise::new(who.place.as_str(), AskKind::Mock, Color::Yellow, text);
        raise.seq = p.posted_hand(&mork_types::state::Sender::Agent(who.key.clone()));
        raise.agent = Some(who.key.clone());
        asks::raise(p, raise);
    }
    true
}

/// Whether `r` is a valid clear reopened-mock offer from the card's mock holder in its room.
pub(super) fn clear_offer(p: &Poster<'_>, c: &Card, who: &Who, r: &Reply, job: &Job) -> bool {
    who.role == Role::Builder
        && who.place.as_str() == c.id.as_str()
        && r.outcome == Outcome::BriefReady
        && open(c)
        && !r.hand.ask
        && r.hand.color != Color::Red
        && !r.hand.message.trim().is_empty()
        && read_request(p, who.place.as_str(), HEADLINE, 0, job)
}

// Only a turn still owed withholds the offer: a retry rereads its news and owes none (fac-514).
fn unread(p: &Poster<'_>, who: &Who, job: &Job) -> bool {
    let Some(a) = p.agent(&who.key) else { return false };
    matches!(a.owed, Some(Owed::Wake)) || a.wake_after || job.delivered.iter().any(|s| !a.taken.contains(s))
}

fn approval_text(c: &Card, config: &Config) -> String {
    let mut text = format!("approve {}'s mock if it looks right, or comment in its room to change it", c.id);
    if let Some(url) = link(c, config) {
        text.push_str(&format!("\n\nmock: {url}"));
    }
    text
}

/// Whether a job read the engine's last request of `headline` in `place`, of seq `from` on, before it launched or
/// during it: an earlier turn cannot offer a later mock's work.
pub(super) fn read_request(p: &Poster<'_>, place: &str, headline: &str, from: u64, job: &Job) -> bool {
    let asks = |m: &&mork_types::state::Message| m.seq >= from && m.from == Sender::Engine && m.headline == headline;
    let asked = p.state.messages_in(place).filter(asks).last();
    asked.is_some_and(|m| {
        job.seen.is_some_and(|seen| m.seq < seen) || p.agent(&job.owner).is_some_and(|a| a.taken.contains(&m.seq))
    })
}

// The approved plan stays fixed; decisions requested at the mock augment it without another brief.
const STEP: &str = "## The mock\n\nThe plan is approved. Mock only the surfaces it names, following the project's written rules for its look, in the mock's folder: edit no tracked repository files while the mock is open, and `built` is refused until it ends. Offer the mock with its link, asking nothing, by ending `brief-ready`. Every turn of yours takes the offer down and closes its approve ask. Your next clear `brief-ready` raises a new ask and notifies the operator again, unless a message to you was left unread: that message already owes you another turn. Approve is refused while the offer is down. Record changes the operator asks for as decisions on the card and make them in the mock. Never return to brief or recap the plan again. Only the operator's approve ends the mock, or visual mode turned off; either asks you to continue the build, with no final recap.";

/// The open mock's context for its holder, or a waiting builder seat, sent when changed.
pub(crate) fn standing(c: &Card, s: &mut Sections<'_>, out: &mut String) {
    // The previous offer is the holder's own words, which its session holds once it wrote them (fac-623).
    let now = match c.draft.as_deref().map(str::trim) {
        Some(d) if s.sends("offer", d) => {
            format!("The mock is not offered during your turn. Its previous offer:\n\n{d}\n")
        }
        Some(_) | None => "The mock is not offered during your turn.\n".to_owned(),
    };
    let step = format!("\n{STEP}\n\n");
    out.push_str(if s.sends("specification", &step) { &step } else { "\n## The mock\n\n" });
    out.push_str(&format!(
        "Where it stands: the operator reopened the approved mock. The build waits for its approve. {now}"
    ));
}

// The brief-time mock's rule for its specification holder, in its standing section.
fn at_brief_rule(c: &Card) -> String {
    let deliverable = c.plan.as_ref().and_then(|p| p.deliverable()).map_or("the current deliverable", |d| &d.name);
    // In Spec no deliverable is planned: the mock holds today's pages and what the outline itself needs (fac-964).
    let screens = if super::facts::outline_approved(c) {
        format!("update the screens {deliverable} changes")
    } else {
        "draft only the card-wide rough screens the outline needs, leaving each deliverable's screens to the session \
         that plans it"
            .to_owned()
    };
    format!(
        "Settle the technical questions first, then make the shared mock yourself: reproduce each page the card \
         changes that it lacks as the page stands today, keeping what the folder already holds, an earlier \
         deliverable's or run's mock included, render and inspect each page the card changes, and then {screens}. \
         Only raise a design ask for a real tradeoff or proposed departure in \
         direction, hierarchy or concrete changes, with that page's screenshot. Settle it before changing the page. \
         On a self-sustained card, say it needs the operator's own answer. \
         Follow the `visual-mocks` skill and the project's written rules for its look. Confine mock \
         edits to `{FOLDER}/` and leave tracked files untouched before approval. Record answered decisions \
         and render the mock from its link in the wall's headless Chromium before each recap. The operator approves \
         a deliverable's plan and mock changes together. Leave the mock untouched while the plan waits for \
         approval. During the approved build, edit the mock only if the operator reopens it."
    )
}

/// The brief-time mock's standing section for its specification holder, sent when changed.
pub(crate) fn at_brief(c: &Card, s: &mut Sections<'_>, out: &mut String) {
    let text = format!("\n## The mock\n\n{}\n", at_brief_rule(c));
    if s.sends("mock", &text) {
        out.push_str(&text);
    }
}

/// A visual card seat's line on its mock, at its session's start.
pub fn line(state: &State, a: &Agent) -> Option<String> {
    let id = crate::messages::places::card_of(state, &a.place)?;
    let c = state.cards.get(&id).filter(|c| c.visual && c.mode == Mode::Full)?;
    let id = &c.id;
    Some(format!(
        "{id} is a visual card. At brief its builder makes the mock itself: once the technical questions are settled, it reproduces and renders today's pages the card changes, then drafts their changes after settling any open design tradeoffs or departures. The plan's approve includes the mock. The mock is kept in the clone's `{FOLDER}/`, untracked and never committed; an earlier run's mock is put back there when a later run's clone is made, and its builder keeps it. The host logs to `{LOG}`. No seat starts or stops it."
    ))
}

/// The live mock address for a seat, including when a turn rereads an earlier request.
pub(crate) fn turn_line(state: &State, a: &Agent, config: &Config) -> Option<String> {
    let id = crate::messages::places::card_of(state, &a.place)?;
    let card = state.cards.get(&id).filter(|c| c.stage.is_live())?;
    let subject = match a.role {
        Role::Builder => card,
        Role::Researcher if card.mode != Mode::Review => card,
        Role::Foreman | Role::Reviewer | Role::Researcher => {
            let id = crate::reviews::gate::reviewed_card_id(state, card)?;
            state.cards.get(id).filter(|c| reviewable(c))?
        }
        Role::Echo => return None,
    };
    subject.mock.filter(|m| m.step != MockStep::Skipped)?;
    let current = match (link(subject, config), config.mork.vite.is_some()) {
        (Some(url), _) => format!("Use {url} to render it."),
        (None, true) => "No port in the configured range is available.".to_owned(),
        (None, false) => "No Vite host is configured.".to_owned(),
    };
    Some(format!("Current mock for {}. {current}\n\n", subject.id))
}

/// The mock port advertised to reviewers while the visual card is live and its mock approved.
pub fn approved_port(c: &Card, config: &Config) -> Option<u16> {
    port(c, config).filter(|_| reviewable(c))
}

fn reviewable(c: &Card) -> bool {
    c.stage.is_live() && c.visual && c.mock.is_some_and(|m| m.step == MockStep::Approved)
}

/// The mock's line in a review round's request, beside the specification its reviewers read.
pub fn for_review(c: &Card, config: &Config) -> String {
    let Some(port) = approved_port(c, config) else { return String::new() };
    let link = super::preview::url(&c.id, port);
    format!(
        "\n\n{} is a visual card: its approved mock is served at {link}. Review the change against the specification and that mock. Judge the mock from a screenshot of that link rendered in the wall's headless Chromium, never from its source files: its own script may draw the approved state when the page runs. For the browser's launch, see \"Headless Chromium\" in the `visual-mocks` skill. Pass the link and this rule to each reviewer whose topic the mock bears on.",
        c.id
    )
}

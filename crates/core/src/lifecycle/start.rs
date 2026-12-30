//! Starting a card (4.3): refused with nothing made, or recorded `starting` first; then the fetch, the clone and
//! `install`, the board's status, and the mode's first turn.

use std::collections::BTreeSet;

use mork_types::action::ActionStatus;
use mork_types::card::{BoardCard, Card, Mode, Stage};
use mork_types::config::Ports;
use mork_types::reply::Role;
use mork_types::state::Agent;
use mork_types::work::Purpose;
use mork_types::{ActionId, CardId};
use serde_json::{Value, json};

use crate::agents::choice::{self, Why};
use crate::agents::foremen;
use crate::decide::{Ctx, Decision, Intent};
use crate::messages::requests::ask_agent;
use crate::post::Poster;
use crate::state::State;
use mork_types::choice::Difficulty;

// A mode word (4.3.1).
fn mode(asked: Option<Mode>) -> Result<Mode, String> {
    match asked.unwrap_or(Mode::Full) {
        m @ (Mode::Full | Mode::Report) => Ok(m),
        Mode::Light => Err("`light` is no longer a mode: start it full".into()),
        Mode::Review => Err("`review` isn't a mode a card starts in: full or report".into()),
    }
}

/// A card that may run, alone or carried (4.3, fac-563): on a configured board, not live, and not done there.
pub(super) fn runnable<'s>(p: &Poster<'s>, id: &CardId, ctx: Ctx<'_>) -> Result<&'s BoardCard, String> {
    let Some(bc) = p.state.board.get(id) else { return Err(format!("no configured board holds {id}")) };
    if let Some(c) = p.card(id).filter(|c| c.stage.is_live()) {
        return Err(format!("{id} is live, at {}", c.stage.as_str()));
    }
    let project = ctx.config.projects.get(&bc.project).ok_or_else(|| format!("no project `{}`", bc.project))?;
    if bc.status == bc.done_status || bc.status == project.statuses.merged {
        return Err(format!("{id} is done on its board ({})", bc.status));
    }
    Ok(bc)
}

// Why a card can't start now, or `Ok`.
fn startable(p: &Poster<'_>, id: &CardId, ctx: Ctx<'_>) -> Result<(), String> {
    runnable(p, id, ctx)?;
    // A closed run's last bundle must keep its commits before a new run replaces the clone (fac-537).
    if crate::agents::closing::clone_going(p.state, id.as_str()) {
        return Err(format!("{id}'s last head is still being kept; start it again once its clone is removed"));
    }
    if crate::agents::closing::removal_held(p.state, id.as_str()) {
        return Err(format!("{id}'s clone removal is held: retry it, which keeps its mock aside, before a new run"));
    }
    super::carried::taken(p.state, id, None).map_or(Ok(()), Err)
}

/// Preview and mock ports remain assigned to their card for its entire live run, a sandbox's until it is gone.
pub fn live_card_ports(state: &State) -> impl Iterator<Item = (u16, &CardId)> {
    let cards = state.cards.values().filter(|c| c.stage.is_live());
    let ports = cards.flat_map(|c| [c.port, c.mock.and_then(|m| m.port)].into_iter().flatten().map(|p| (p, &c.id)));
    ports.chain(state.sandboxes.values().map(|s| (s.port, &s.card)))
}

/// The configured range of concrete preview and mock ports.
pub fn port_range(configured: &str) -> Option<std::ops::RangeInclusive<u16>> {
    let (from, to) = configured.split_once('-')?;
    let (from, to): (u16, u16) = (from.trim().parse().ok()?, to.trim().parse().ok()?);
    Some(from.max(1)..=to)
}

pub(crate) fn port(p: &Poster<'_>, ctx: Ctx<'_>) -> Option<u16> {
    port_beside(p, ctx, &Default::default())
}

// No other card's or project's `host_ports` may lead to the preview of a card in containers.
fn contained_port(p: &Poster<'_>, ctx: Ctx<'_>) -> Option<u16> {
    let shared = ctx.config.projects.values().flat_map(|x| Ports::each(&x.host_ports)).collect();
    port_beside(p, ctx, &shared)
}

fn port_beside(p: &Poster<'_>, ctx: Ctx<'_>, shared: &BTreeSet<u16>) -> Option<u16> {
    let mut used: BTreeSet<_> = live_card_ports(p.state).map(|(port, _)| port).collect();
    used.extend(p.live_card_ports());
    used.extend(ctx.config.mork.web_port);
    used.extend(ctx.config.tunnels.values().map(|t| t.port));
    let taken = |n: &u16| used.contains(n) || shared.contains(n) || ctx.unavailable_ports.contains(n);
    port_range(&ctx.config.mork.port_range)?.find(|n| !taken(n))
}

// Refusal must precede the fetch, clone and first turn of a new run.
fn start_in(
    p: &mut Poster<'_>,
    id: &CardId,
    mode: Mode,
    options: Options,
    mut agent: Agent,
    ctx: Ctx<'_>,
) -> Result<(), String> {
    let (mut c, bc, prior) = prepared(p, id, mode, &options.carries, ctx)?;
    c.fixes = options.fixes.map(|id| super::routing_input::fixed(p, &id, &bc.project)).transpose()?;
    c.description = bc.description.clone();
    let sandboxed = crate::sandbox::selected(&c.project, mode, ctx);
    if sandboxed && options.visual {
        return Err(format!("{id}'s builder runs in a sandbox, where no mock can be made: start it without --visual"));
    }
    if sandboxed && !crate::attachments::of_run(p.state, &c).is_empty() {
        return Err(format!(
            "{id}'s builder runs in a sandbox, which can't be given its attachments: detach them first"
        ));
    }
    let visual = !sandboxed && super::visual::of_run(&c, options.visual, prior.as_ref())?;
    let owns = crate::container::clones::owns(&c);
    if visual && owns {
        return Err(format!(
            "{id}'s builder runs in a container, where no mock can be made: a visual card, or one whose last run was \
             visual, can't start in {}",
            bc.project
        ));
    }
    super::stops::stop_owed(p, id, ctx);
    c.acceptance = bc.acceptance.clone();
    // A report's containers serve no preview, so its card takes none of the host's ports.
    c.port = match (owns, mode) {
        (false, _) => port(p, ctx),
        (true, Mode::Full) => contained_port(p, ctx),
        (true, _) => None,
    };
    if let Some(prior) = prior.as_ref().filter(|x| x.mode != Mode::Review && mode != Mode::Review) {
        continued(&mut c, prior);
        crate::attachments::displaced(p, prior, &c.project);
        // A branch an earlier run published keeps its name, whatever the push now refuses (fac-394).
        if prior.pushed.is_none() && prior.pr.is_none() {
            crate::lifecycle::branches::rebuild(p, &mut c, ctx);
        }
    }
    c.visual = visual;
    c.first_seq = p.state.next_seq;
    p.put_card(c.clone());
    crate::sandbox::reserve(p, &c, ctx)?;
    choice::assign(p, &mut agent, Why::Start, None, ctx)?;
    start_seats(p, &c, agent);
    // Merged since the last list, a carried PR would land the run: it is read at once (fac-171).
    if c.pr_unconfirmed {
        p.intent(Intent::ReadPr { card: id.clone() });
    }
    let data = json!({"run":c.run,"mode":mode,"fixes":c.fixes});
    p.touch_place(id.as_str());
    p.journal("card.start", Some(id.as_str()), data);
    p.fetch(&bc.project);
    Ok(())
}

// A new run keeps no live seats from its previous run.
fn start_seats(p: &mut Poster<'_>, c: &Card, seat: Agent) {
    let prefix = format!("{}/", c.id);
    for key in p.state.agents.keys().filter(|k| k.as_str().starts_with(&prefix) && **k != seat.key) {
        p.remove_agent(key);
    }
    foremen::start_foreman(p, c, seat);
}

/// Board form eligibility depends on the card and mode before the operator rates its seat.
pub(crate) fn eligible(state: &State, id: &CardId, mode: Mode, carries: &[CardId], ctx: Ctx<'_>) -> bool {
    prepared(&Poster::for_ctx(state, ctx), id, mode, carries, ctx).is_ok()
}

fn prepared<'s>(
    p: &Poster<'s>,
    id: &CardId,
    mode: Mode,
    carries: &[CardId],
    ctx: Ctx<'_>,
) -> Result<(Card, &'s BoardCard, Option<Card>), String> {
    startable(p, id, ctx)?;
    let bc = p.state.board.get(id).ok_or_else(|| format!("no configured board holds {id}"))?;
    crate::sandbox::room(p.state, &bc.project, mode, ctx)?;
    let prior = p.card(id);
    let run = prior.as_ref().map_or(1, |c| c.run + 1);
    let mut c = Card::new(id.clone(), &bc.project, &bc.title, mode, run, p.now);
    c.contained = matches!(mode, Mode::Report | Mode::Full) && crate::container::selected(&bc.project, ctx);
    crate::container::clones::startable(&c, ctx)?;
    c.carries = super::carried::members(p, id, mode, carries, prior.as_ref(), ctx)?;
    if let Some(rid) = reviewed(p, id, prior.as_ref(), mode, &c, ctx) {
        return Err(format!("{rid}, the operator's review of {id}'s branch, is under way: `done {rid}` first"));
    }
    Ok((c, bc, prior))
}

// The live review of the branch a full card would take, which its gate never replaces.
fn reviewed(p: &Poster<'_>, id: &CardId, prior: Option<&Card>, mode: Mode, c: &Card, ctx: Ctx<'_>) -> Option<CardId> {
    let branch = prior.filter(|x| x.mode != Mode::Review).and_then(|x| x.branch.clone());
    let branch = branch.unwrap_or_else(|| crate::board::tickets::branch(p.state, c, ctx.config));
    let rid = crate::reviews::cards::branch_id(c.project.as_str(), &branch);
    (mode == Mode::Full).then(|| crate::reviews::gate::taken(p, &rid, id)).flatten()
}

// A later run goes on with the card's branch (fac-111): at its tip, its candidate pushed on top of
// the one published, into the same PR. A landed run's work is in the base: it starts there.
fn continued(c: &mut Card, prior: &Card) {
    c.branch = prior.branch.clone();
    if prior.stage != Stage::Done {
        c.pushed = prior.pushed.clone();
        c.previous_push = prior.previous_push.clone();
        c.pushed_head = prior.pushed_head.clone();
        c.verified_pushes = prior.verified_pushes.clone();
        // Its PR is the run's once read open (fac-171): the poll's list can be older than its merge.
        // Another project's number would name an unrelated PR of this one, whose review would get the card's files.
        c.pr = prior.pr.filter(|_| prior.project == c.project);
        c.pr_unconfirmed = c.pr.is_some();
        c.carried_push = c.pr.and(prior.pushed.clone());
        c.continues = prior.head.clone().or_else(|| prior.continues.clone());
    }
}

/// What a `start` names beside its card, mode and difficulty.
pub struct Options {
    pub visual: bool,
    pub carries: Vec<CardId>,
    pub fixes: Option<CardId>,
}

/// Starts a run at its own seat's difficulty with optional mode and visual mode.
pub fn start(
    state: &State,
    card: &str,
    asked: Option<Mode>,
    options: Options,
    difficulty: &str,
    ctx: Ctx<'_>,
) -> Decision {
    let m = match mode(asked) {
        Ok(m) => m,
        Err(e) => return Decision::refused(e),
    };
    let id = CardId::new(card);
    let mut seat = foremen::seat(&id, m);
    match Difficulty::for_start(seat.seat.as_str(), difficulty) {
        Ok(rating) => seat.difficulty = Some(rating),
        Err(e) => return Decision::refused(e),
    }
    let mut p = Poster::for_ctx(state, ctx);
    if let Err(e) = start_in(&mut p, &id, m, options, seat, ctx) {
        return Decision::refused(e);
    }
    let mut d = Decision::ok(json!({"start": {"card": card}}));
    p.finish(&mut d);
    d
}

/// A fetch returned: the cards starting on its project get their base tip, their branch and
/// their clone; a colleague's review card its own (fac-95).
pub fn fetched(p: &mut Poster<'_>, project: &str, result: &Value, ctx: Ctx<'_>) {
    let Some(tip) = result.get("base_tip").and_then(Value::as_str).map(mork_types::Sha::new) else { return };
    let starting: Vec<Card> = p
        .state
        .cards
        .values()
        .map(|c| p.card(&c.id).unwrap_or(c.clone()))
        .chain(p.all_new_cards())
        .filter(|c| c.project == project && c.stage == Stage::Starting && c.base_tip.is_none())
        .collect();
    for mut c in starting {
        if c.mode == Mode::Review {
            crate::reviews::cards::fetched(p, c, &tip, result, ctx);
            continue;
        }
        // One branch per card, whatever its run: a later run goes on with it (fac-111).
        let branch = c.branch.clone().unwrap_or_else(|| crate::board::tickets::branch(p.state, &c, ctx.config));
        let at = continued_at(&c, &branch, result).unwrap_or_else(|| tip.clone());
        super::routing_input::base(p, &mut c, &tip, &at);
        c.base_tip = Some(tip.clone());
        c.branch = Some(branch.clone());
        super::lookback::fetched(&mut c, &at);
        // Contained report seats each get a detached clone at `at` in their own container, with no host clone or install.
        if c.contained && c.mode == Mode::Report {
            c.seeded = Some(at);
            p.put_card(c.clone());
            made(p, c, ctx);
            continue;
        }
        let id = c.id.clone();
        p.put_card(c);
        crate::sandbox::based(p, &id, &at);
        p.intent(Intent::StartJob { purpose: Purpose::Clone { card: id, at, branch } });
    }
}

// Where a later run's clone starts (fac-111): a head its run took and never published goes on;
// else its branch's tip as this fetch read it, a publication's merge or a newer push in it.
fn continued_at(c: &Card, branch: &str, result: &Value) -> Option<mork_types::Sha> {
    if c.continues.is_none() && c.pushed.is_none() {
        return None;
    }
    let unpublished = c.continues.clone().filter(|h| c.pushed_head.as_ref() != Some(h));
    let tip = result.get("tips").and_then(|t| t.get(branch)).and_then(Value::as_str).map(mork_types::Sha::new);
    unpublished.or(tip).or_else(|| c.continues.clone())
}

/// The clone is made: `install`, or the card's run goes on.
pub fn cloned(p: &mut Poster<'_>, mut card: Card, v: &Value, ctx: Ctx<'_>) {
    if card.stage != Stage::Starting {
        return;
    }
    super::lookback::cloned(&mut card, v);
    // The kept copy goes only once its put-back is recorded (fac-591).
    if let Some(m) = v.get("mock") {
        p.journal("mock.restored", Some(card.id.as_str()), m.clone());
        p.intent(Intent::DropMock { card: card.id.clone() });
    }
    if let Some(fork) = v.get("fork").and_then(Value::as_str) {
        card.fork = Some(mork_types::Sha::new(fork));
    }
    p.put_card(card.clone());
    let install = ctx.config.projects.get(&card.project).and_then(|pr| pr.install.clone());
    if install.is_some() {
        p.intent(Intent::StartJob { purpose: Purpose::Install { card: card.id.clone(), cloned: None } });
    } else {
        made(p, card, ctx);
    }
}

/// Everything made: the board's status, its own card's and each it carries, then the mode's first turn once this
/// run's writes are done (4.3.3, M3.23). A card with no board file goes straight on.
pub fn made(p: &mut Poster<'_>, mut card: Card, ctx: Ctx<'_>) {
    if card.stage != Stage::Starting || crate::sandbox::awaited(p, &card.id) {
        return;
    }
    if let Some(project) = ctx.config.projects.get(&card.project) {
        let of: Vec<CardId> = super::carried::cards(&card).cloned().collect();
        let started = &project.statuses.started;
        let ids: Vec<ActionId> =
            of.iter().filter_map(|k| super::carried::status_write(p, &card, k, started, false)).collect();
        if !written(p, &ids) {
            card.awaits = Some(ids);
            p.put_card(card);
            return;
        }
    }
    first_turn(p, card, ctx);
}

// A dropped write is never done: the run waits, whatever its other writes do.
fn written(p: &Poster<'_>, ids: &[ActionId]) -> bool {
    ids.iter().all(|id| p.action(id.as_str()).is_some_and(|a| a.status == ActionStatus::Done))
}

/// A starting run's board write is done: its first turn, once all the writes it waits for are (4.3.3, M3.23).
pub fn status_written(p: &mut Poster<'_>, card: Card, id: &ActionId, ctx: Ctx<'_>) {
    if card.stage != Stage::Starting {
        return;
    }
    if card.awaits.as_ref().is_some_and(|ids| ids.contains(id) && written(p, ids)) {
        first_turn(p, card, ctx);
    }
}

/// Headline of the engine's first specification-check request on a full card.
pub(super) const AGREE_HEADLINE: &str = "Check the specification";

fn first_turn(p: &mut Poster<'_>, mut card: Card, ctx: Ctx<'_>) {
    let id = card.id.clone();
    card.stage = if card.mode == Mode::Report { Stage::Report } else { Stage::Brief };
    card.awaits = Some(Vec::new());
    p.put_card(card.clone());
    // A visual brief starts with its mock open for the builder (fac-916).
    let visual = card.visual && card.mode == Mode::Full;
    if visual {
        super::visual::open(p, &mut card, ctx);
        p.put_card(card.clone());
    }
    let (role, headline, text) = match card.mode {
        Mode::Report => (Role::Foreman, "Write the report", report_request(&id)),
        Mode::Full => {
            let mut text = first(&card) + &carrying(&card);
            if visual {
                text = format!("{text}\n\n{}", super::visual::mock_words(&card, ctx.config));
            }
            (Role::Builder, AGREE_HEADLINE, text)
        }
        Mode::Light | Mode::Review => return,
    };
    ask_agent(p, &id, role, headline, &text);
}

// The cards a full run carries, which its specification covers with its own (fac-563).
pub(super) fn carrying(card: &Card) -> String {
    let ids: Vec<&str> = card.carries.iter().map(|k| k.id.as_str()).collect();
    match ids.as_slice() {
        [] => String::new(),
        _ => format!(
            " This run carries {} too, shown after {} in your card: one specification, plan, branch and merge covers \
             them all.",
            ids.join(", "),
            card.id
        ),
    }
}

// A report card's request for its report, at its start.
fn report_request(id: &CardId) -> String {
    format!(
        "Write the report {id} asks for, from its card and the code. End with `report-ready`, its findings included."
    )
}

/// The first specification-check request to the builder.
pub(super) fn first(card: &Card) -> String {
    let id = &card.id;
    let writes = if card.visual {
        "Edit no tracked repository files in the first session. The mock in `.git/mork-mock/` is yours to make, as the visual brief says."
    } else {
        "Write, edit and commit nothing in the first session."
    };
    format!(
        "The specification on {id} was agreed in the project orchestrator conversation. This first session checks it \
         against the code, with no layer-by-layer co-design and no per-deliverable plan yet. Scout first: read the \
         card and what it names, and spawn researchers for bounded questions the check depends on. {writes} Check \
         assumptions, missed cases, failure paths and conflicts with existing code; propose a simpler alternative or \
         recommend dropping the approach if warranted. Raise each challenge as an ask in your flagged hand (routed to \
         the project's orchestrator; never send a specification question as a direct message to the orchestrator, \
         which is for mechanical needs only). An explicit decision of the orchestrator's settles only its stated \
         scope (a confirmed revision it relays included) — record it with `card.change --decision` citing the ask — \
         while a question, reaction, suggestion or notification settles nothing, and answering a work question \
         approves no build and grants no reserved action. Cut the card into ordered deliverables, one by default, and \
         record each title, intent and builder topic rating with `deliverables` (`Title | Intent | Difficulty`). Once \
         challenges are resolved, recap the outline asking nothing, with its sketch in `changes` and `code_shape`, a \
         sentence or two on what the card will do in `message`, what the first deliverable's fresh session must know \
         in `handoff` and `review` null, and end `brief-ready`. The offered outline raises an `approve-brief` ask and \
         waits for `approve`: on a non-visual card it routes to the project's orchestrator (the operator may also \
         approve); a visual card's waits for the operator alone. At that approval your researchers are released and a \
         fresh session, rated from `deliverables`, plans and builds the first deliverable, its checkout writable once \
         its plan is approved; each later deliverable starts in a fresh session at its own `deliverables` rating after \
         the previous one's `built` (`handoff` alone)."
    )
}

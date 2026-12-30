//! A board card's attached files: who may change them, when they are frozen, what a change does to the card's run and
//! PR review, which seats get them, and the bounded words said of them.

use mork_types::attachments::Attachments;
use mork_types::card::{BoardCard, Card, Mode, Stage};
use mork_types::protocol::{ErrorBody, ErrorCode};
use mork_types::reply::Role;
use mork_types::state::{Agent, Job, Sender};
use mork_types::{CardId, Command};
use serde_json::{Value, json};

use crate::decide::{Ctx, Decision};
use crate::post::Poster;
use crate::state::{Change, State};

/// Where a walled or container seat finds its cards' folders, each by its card's id.
pub const AT: &str = "/run/mork/attachments";
/// The variable that names that folder to a seat, wherever it runs.
pub const ENV: &str = "MORK_ATTACHMENTS";

const NAMED: usize = 10;
const NAME_CHARS: usize = 80;
const PAGE_FILES: usize = 1000;
const PAGE_BYTES: usize = 256 << 10;

/// The board card a command names, exactly or in lowercase.
pub fn board_card<'s>(state: &'s State, card: &CardId) -> Option<&'s BoardCard> {
    state.board.get(card).or_else(|| state.board.get(&CardId::new(card.to_lowercase())))
}

/// Changing a card's attachments is the operator's or its own project's orchestrator's.
pub(crate) fn buzz(state: &State, from: &Sender, cmd: &Command) -> Option<ErrorBody> {
    let (Command::CardAttach { card, .. } | Command::CardAttachFile { card, .. } | Command::CardDetach { card, .. }) =
        cmd
    else {
        return None;
    };
    let own = |p: &mork_types::ProjectId| board_card(state, card).is_some_and(|b| b.project == *p);
    if *from == Sender::Operator || matches!(from, Sender::Orchestrator(p) if own(p)) {
        return None;
    }
    let words = format!("Changing {card}'s attachments is the operator's or its own project's orchestrator's.");
    Some(ErrorBody::new(ErrorCode::Buzz, words))
}

/// The runs that ever held the card, its own and those carrying it, among those the state holds.
pub(crate) fn runs<'s>(state: &'s State, id: &CardId) -> impl Iterator<Item = &'s Card> {
    let of = move |c: &&Card| c.mode != Mode::Review && (c.id == *id || c.carries.iter().any(|k| k.id == *id));
    state.cards.values().filter(of)
}

/// The PR review cards of those runs.
pub(crate) fn pr_reviews(state: &State, id: &CardId) -> Vec<CardId> {
    runs(state, id).filter_map(|c| Some(crate::reviews::cards::card_id(c.project.as_str(), c.pr?))).collect()
}

/// The board card whose attachments may change now, or why they can't.
pub fn changeable<'s>(state: &'s State, card: &CardId) -> Result<&'s BoardCard, String> {
    let bc = board_card(state, card).ok_or_else(|| format!("no configured board holds {card}"))?;
    let id = &bc.id;
    if let Some(run) = runs(state, id).find(|c| c.stage.is_live()) {
        let whose = if run.id == *id { String::new() } else { format!(", which carries {id}") };
        if state.sandboxes.contains_key(&run.id) {
            return Err(format!("{}{whose} runs in a sandbox, which can't be given attachments", run.id));
        }
        if run.mode == Mode::Full && crate::lifecycle::facts::outline_approved(run) {
            return Err(format!(
                "{id}'s attachments are frozen: {}{whose} has an approved outline. `brief {}` reopens them, and the \
                 change then needs a new outline and a new review",
                run.id, run.id
            ));
        }
    }
    let live = |r: &&CardId| state.cards.get(*r).is_some_and(|c| c.stage.is_live() && crate::reviews::gate::entry(c));
    if let Some(review) = pr_reviews(state, id).iter().find(live) {
        return Err(format!("{id}'s attachments are frozen while {review}, the review of its PR, is live"));
    }
    Ok(bc)
}

/// Records a version the engine kept, and tells the card's run of it.
pub(crate) fn kept(state: &State, set: &Attachments, names: &[String], ctx: Ctx<'_>) -> Decision {
    if let Err(why) = changeable(state, &set.card) {
        return Decision::refused(why);
    }
    let mut p = Poster::for_ctx(state, ctx);
    p.other.push(Change::PutAttachments(Box::new(set.clone())));
    for id in pr_reviews(state, &set.card) {
        restart(&mut p, &id);
    }
    let run = runs(state, &set.card).find(|c| c.stage.is_live()).and_then(|c| p.card(&c.id));
    if let Some(run) = run {
        tell(&mut p, run, set);
    }
    let (first, more) = named(names.iter().map(String::as_str));
    let data = json!({"version": set.version, "by": set.by.label(), "names": first, "more": more,
                      "files": set.files.len(), "bytes": set.bytes()});
    p.journal("card.attached", Some(set.card.as_str()), data);
    let mut d = Decision::ok(json!({"card": set.card, "version": set.version, "files": set.files.len(),
                                    "bytes": set.bytes()}));
    p.finish(&mut d);
    d
}

// An ended PR review judged the earlier files: once it reopens, nothing it approved counts.
fn restart(p: &mut Poster<'_>, id: &CardId) {
    let Some(mut rc) = p.card(id) else { return };
    let Some(review) = rc.review.as_deref_mut() else { return };
    review.approved.clear();
    review.finished = None;
    review.afresh = Some(review.rounds.last().map_or(1, |r| r.n + 1));
    p.put_card(rc);
}

fn tell(p: &mut Poster<'_>, mut run: Card, set: &Attachments) {
    let id = run.id.clone();
    let now = if set.files.is_empty() { format!("{} has no attachments any more.", set.card) } else { words(set) };
    let lead = format!("{}'s attachments changed, part of its specification. {now}", set.card);
    if run.mode == Mode::Full && run.stage == Stage::Brief {
        // Withdrawn first: a request doesn't wake a builder whose recap waits.
        if crate::lifecycle::brief::redraft(p, &mut run) {
            p.put_card(run.clone());
        }
        let text = format!(
            "{lead}\n\nYour turn that takes this request has these files. Check the specification against them, then \
             recap: a recap from a turn begun before this request doesn't count."
        );
        run.attached = Some(crate::messages::requests::ask_agent(p, &id, Role::Builder, "Attachments changed", &text));
        p.put_card(run);
    } else if run.stage != Stage::Starting {
        let text = format!("{lead} Your next turn has them.");
        crate::messages::announce::to_card(p, &id, &format!("{}'s attachments changed", set.card), &text);
    }
}

/// Whether the turn began before its builder's latest request about changed attachments, whose files it never had.
pub(crate) fn unread(card: &Card, job: &Job) -> bool {
    card.attached.is_some_and(|seq| job.seen.is_none_or(|seen| seen <= seq))
}

/// The card's files, when it has any.
pub fn of_card<'s>(state: &'s State, id: &CardId) -> Option<&'s Attachments> {
    state.attachments.get(id).filter(|a| !a.files.is_empty())
}

/// The files of a run's cards: its own and those it carries.
pub fn of_run<'s>(state: &'s State, run: &Card) -> Vec<&'s Attachments> {
    std::iter::once(&run.id).chain(run.carries.iter().map(|k| &k.id)).filter_map(|id| of_card(state, id)).collect()
}

/// The files a seat's turn is given: its card's, or on a review of one of our cards that card's. None on its closing turn.
pub fn of_seat<'s>(state: &'s State, a: &Agent) -> Vec<&'s Attachments> {
    if crate::agents::closing::ending_turn(a) {
        return Vec::new();
    }
    let card = crate::messages::places::card_of(state, &a.place).and_then(|id| state.cards.get(&id));
    let Some(card) = card else { return Vec::new() };
    let subject = crate::reviews::gate::reviewed_card_id(state, card).and_then(|id| state.cards.get(id));
    of_run(state, subject.unwrap_or(card))
}

/// What a seat's prompt says of a card's files; nothing when it has none.
pub(crate) fn section(state: &State, id: &CardId) -> String {
    of_card(state, id).map(|a| format!("\nAttachments, part of the specification: {}\n", words(a))).unwrap_or_default()
}

fn words(a: &Attachments) -> String {
    let (names, more) = named(a.items.iter().map(|i| i.name.as_str()));
    let names: Vec<String> = names.iter().map(|n| format!("`{n}`")).collect();
    let more = if more == 0 { String::new() } else { format!(" and {more} more") };
    let id = &a.card;
    format!(
        "version {} of {id}'s files, {} in all, {}. They are read-only in `{AT}/{id}/files/`, or without a wall in \
         `${ENV}/{id}/files/`. At the top: {}{more}. `list.txt` beside `files/` lists every path with its size, as \
         does `mork ctl card.files {id}`.",
        a.version,
        a.files.len(),
        size(a.bytes()),
        names.join(", ")
    )
}

fn size(bytes: u64) -> String {
    match bytes {
        b if b >= 1 << 20 => format!("{}.{} MiB", b >> 20, ((b % (1 << 20)) * 10) >> 20),
        b if b >= 1 << 10 => format!("{} KiB", b >> 10),
        b => format!("{b} bytes"),
    }
}

// The first few names, each cut when long, and how many more there are.
fn named<'n>(names: impl Iterator<Item = &'n str>) -> (Vec<String>, usize) {
    let all: Vec<&str> = names.collect();
    let cut = |n: &&str| match n.char_indices().nth(NAME_CHARS) {
        Some((at, _)) => format!("{}…", &n[..at]),
        None => (*n).to_owned(),
    };
    (all.iter().take(NAMED).map(cut).collect(), all.len().saturating_sub(NAMED))
}

/// What `card.show` says of a card's files: null when it has none.
pub(crate) fn summary(state: &State, id: &CardId) -> Value {
    let Some(a) = of_card(state, id) else { return Value::Null };
    let (names, more) = named(a.items.iter().map(|i| i.name.as_str()));
    json!({"version": a.version, "files": a.files.len(), "bytes": a.bytes(), "names": names, "more": more,
           "by": a.by.label(), "at_ms": a.at_ms, "folder": format!("{AT}/{id}/files"),
           "listing": format!("mork ctl card.files {id}")})
}

/// A page of the listing after its first `from` files, with where the next one starts, if any is left.
pub fn page(a: &Attachments, from: u64) -> Value {
    let from = usize::try_from(from).unwrap_or(usize::MAX).min(a.files.len());
    let mut bytes = 0;
    let fits = |f: &&mork_types::attachments::Entry| {
        bytes += f.path.len();
        bytes <= PAGE_BYTES
    };
    let files: Vec<Value> = a.files[from..]
        .iter()
        .take(PAGE_FILES)
        .take_while(fits)
        .map(|f| json!({"path": f.path, "size": f.size}))
        .collect();
    let next = from + files.len();
    json!({"card": a.card, "version": a.version, "count": a.files.len(), "files": files,
           "next": (next < a.files.len()).then_some(next)})
}

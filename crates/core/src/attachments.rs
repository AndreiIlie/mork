//! A board card's attached files: who may change them, when they are frozen, what a change does to the card's run and
//! PR review, which seats get them, and the bounded words said of them.

use std::collections::BTreeSet;

use mork_types::attachments::Attachments;
use mork_types::card::{BoardCard, Card, Mode, Stage};
use mork_types::protocol::{ErrorBody, ErrorCode};
use mork_types::reply::Role;
use mork_types::state::{Agent, Job, Sender};
use mork_types::{CardId, Command, ProjectId};
use serde_json::{Value, json};

use crate::decide::{Ctx, Decision};
use crate::lifecycle::carried;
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
    let own = |p: &ProjectId| board_card(state, card).is_some_and(|b| b.project == *p);
    if *from == Sender::Operator || matches!(from, Sender::Orchestrator(p) if own(p)) {
        return None;
    }
    let words = format!("Changing {card}'s attachments is the operator's or its own project's orchestrator's.");
    Some(ErrorBody::new(ErrorCode::Buzz, words))
}

/// The project's runs that ever held its card, the card's own and those carrying it, among those the state holds.
pub(crate) fn runs<'s>(state: &'s State, project: &ProjectId, id: &CardId) -> impl Iterator<Item = &'s Card> {
    let ours = move |c: &&Card| c.mode != Mode::Review && c.project == *project;
    state.cards.values().filter(ours).filter(move |c| carried::cards(c).any(|k| k == id))
}

/// The PR review cards of those runs, and of runs whose records are gone.
pub(crate) fn pr_reviews(state: &State, project: &ProjectId, id: &CardId) -> BTreeSet<CardId> {
    let gone = stored(state, project, id).into_iter().flat_map(|a| a.prs.iter().copied());
    let prs = runs(state, project, id).filter_map(|c| c.pr).chain(gone);
    prs.map(|pr| crate::reviews::cards::card_id(project.as_str(), pr)).collect()
}

/// A run of `project` takes the place of `prior`: when that was another project's, its files remember the PR they were
/// reviewed for, which nothing else will.
pub(crate) fn displaced(p: &mut Poster<'_>, prior: &Card, project: &ProjectId) {
    let Some(pr) = prior.pr.filter(|_| prior.project != *project) else { return };
    for set in of_run(p.state, prior) {
        let mut set = set.clone();
        set.prs.insert(pr);
        p.other.push(Change::PutAttachments(Box::new(set)));
    }
}

/// The board card whose attachments may change now, or why they can't.
pub fn changeable<'s>(state: &'s State, card: &CardId) -> Result<&'s BoardCard, String> {
    let bc = board_card(state, card).ok_or_else(|| format!("no configured board holds {card}"))?;
    let id = &bc.id;
    if let Some(run) = runs(state, &bc.project, id).find(|c| c.stage.is_live()) {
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
    if let Some(review) = pr_reviews(state, &bc.project, id).iter().find(live) {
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
    for id in pr_reviews(state, &set.project, &set.card) {
        restart(&mut p, &id);
    }
    let run = runs(state, &set.project, &set.card).find(|c| c.stage.is_live()).and_then(|c| p.card(&c.id));
    if let Some(run) = run {
        tell(&mut p, run, set);
    }
    let (first, more) = named(names.iter().map(String::as_str));
    let data = json!({"project": set.project, "version": set.version, "by": set.by.label(), "names": first, "more": more,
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
    review.restart();
    review.finished = None;
    p.put_card(rc);
}

fn tell(p: &mut Poster<'_>, mut run: Card, set: &Attachments) {
    let id = run.id.clone();
    let headline = format!("{}'s attachments changed", set.card);
    let now = if set.files.is_empty() {
        format!("{} has no attachments any more.", set.card)
    } else {
        // Neither names nor sizes: a later card of another project with this id shares the rooms these words stay in.
        format!("Your next turn has version {} of them, and its prompt says what they are.", set.version)
    };
    let lead = format!("{headline}, part of its specification. {now}");
    if run.mode == Mode::Full && run.stage == Stage::Brief {
        // Withdrawn first: a request doesn't wake a builder whose recap waits.
        if crate::lifecycle::brief::redraft(p, &mut run) {
            p.put_card(run.clone());
        }
        let text = format!(
            "{lead}\n\nThe turn that takes this request has these files. Check the specification against them, then \
             recap: a recap from a turn begun before this request doesn't count."
        );
        run.attached = Some(crate::messages::requests::ask_agent(p, &id, Role::Builder, "Attachments changed", &text));
        p.put_card(run);
        crate::messages::announce::to_dms(p, &id, &headline, &lead);
    } else if run.stage != Stage::Starting {
        crate::messages::announce::to_card(p, &id, &headline, &lead);
    }
}

/// Whether the turn began before its builder's latest request about changed attachments, whose files it never had.
pub(crate) fn unread(card: &Card, job: &Job) -> bool {
    card.attached.is_some_and(|seq| job.seen.is_none_or(|seen| seen <= seq))
}

/// The project's card's current set, an empty one too.
pub fn stored<'s>(state: &'s State, project: &ProjectId, id: &CardId) -> Option<&'s Attachments> {
    state.attachments.get(&(project.clone(), id.clone()))
}

/// The project's card's files, when it has any.
pub fn of_card<'s>(state: &'s State, project: &ProjectId, id: &CardId) -> Option<&'s Attachments> {
    stored(state, project, id).filter(|a| !a.files.is_empty())
}

/// The files of a run's cards: its own and those it carries.
pub fn of_run<'s>(state: &'s State, run: &Card) -> Vec<&'s Attachments> {
    carried::cards(run).filter_map(|id| of_card(state, &run.project, id)).collect()
}

fn card_of<'s>(state: &'s State, a: &Agent) -> Option<&'s Card> {
    crate::messages::places::card_of(state, &a.place).and_then(|id| state.cards.get(&id))
}

// The PR a card reviews by itself, with its project.
fn reviewed_pr(rc: &Card) -> Option<(&ProjectId, u64)> {
    rc.pr.filter(|_| crate::reviews::gate::entry(rc)).map(|pr| (&rc.project, pr))
}

// The card a review card judges. A PR's keeps it once that card is closed: its rounds go on against the same files.
fn reviewed<'s>(state: &'s State, rc: &Card) -> Option<&'s Card> {
    if let Some(id) = crate::reviews::gate::subject_of(rc) {
        return state.cards.get(id).filter(|c| c.project == rc.project);
    }
    let (project, pr) = reviewed_pr(rc)?;
    let holds = |c: &&Card| c.mode != Mode::Review && c.project == *project && c.pr == Some(pr);
    state.cards.values().filter(holds).max_by_key(|c| (c.stage.is_live(), c.started_ms))
}

/// The PR a seat reviews when the state holds no card of ours for it, though one the store holds may have attachments.
pub fn unheld_pr<'s>(state: &'s State, a: &Agent) -> Option<(&'s ProjectId, u64)> {
    let rc = card_of(state, a)?;
    let (project, pr) = reviewed_pr(rc)?;
    let attached = state.attachments.values().any(|s| s.project == *project && !s.files.is_empty());
    (attached && reviewed(state, rc).is_none()).then_some((project, pr))
}

/// The files a seat's turn is given: its card's, or on a review of one of our cards that card's. None on its closing turn.
pub fn of_seat<'s>(state: &'s State, a: &Agent) -> Vec<&'s Attachments> {
    let Some((project, cards)) = cards_of(state, a) else { return Vec::new() };
    cards.into_iter().filter_map(|id| of_card(state, project, id)).collect()
}

// The cards whose files a seat's turn is given, with their project; none on its closing turn.
fn cards_of<'s>(state: &'s State, a: &Agent) -> Option<(&'s ProjectId, Vec<&'s CardId>)> {
    let card = card_of(state, a).filter(|_| !crate::agents::closing::ending_turn(a))?;
    let run = reviewed(state, card);
    if let Some((project, pr)) = reviewed_pr(card).filter(|_| run.is_none()) {
        let its = |s: &&Attachments| s.project == *project && s.prs.contains(&pr);
        return Some((project, state.attachments.values().filter(its).map(|s| &s.card).collect()));
    }
    let run = run.unwrap_or(card);
    Some((&run.project, carried::cards(run).collect()))
}

/// What a seat's prompt says of a card's files; nothing when it has none.
pub(crate) fn section(state: &State, project: &ProjectId, id: &CardId) -> String {
    of_card(state, project, id).map(said).unwrap_or_default()
}

const LEAD: &str = "Attachments, part of the specification: ";

fn said(a: &Attachments) -> String {
    format!("\n{LEAD}{}\n", words(a))
}

/// What a turn is told of the files it is given that `told`, what its prompt or session already says, doesn't: a
/// resumed session or a saved prompt may name an earlier version.
pub(crate) fn current(state: &State, a: &Agent, told: &str) -> String {
    let Some((project, cards)) = cards_of(state, a) else { return String::new() };
    let named = |id: &CardId| {
        let its = format!(" of {id}'s files, ");
        told.lines().any(|line| line.starts_with(LEAD) && line.contains(&its))
    };
    let now = |id: &CardId| match of_card(state, project, id) {
        Some(set) => Some(said(set)).filter(|s| !told.contains(s.as_str())),
        None => named(id).then(|| format!("\n{LEAD}{id} has none any more.\n")),
    };
    cards.into_iter().filter_map(now).collect()
}

// Where a card's files are to a seat in a wall or a container, and to one without.
fn folders(id: &CardId) -> (String, String) {
    (format!("{AT}/{id}/files"), format!("${ENV}/{id}/files"))
}

fn words(a: &Attachments) -> String {
    let (names, more) = named(a.items.iter().map(|i| i.name.as_str()));
    let names: Vec<String> = names.iter().map(|n| format!("`{n}`")).collect();
    let more = if more == 0 { String::new() } else { format!(" and {more} more") };
    let id = &a.card;
    let (folder, unwalled) = folders(id);
    format!(
        "version {} of {id}'s files, {} in all, {}. They are read-only in `{folder}/`, or without a wall in \
         `{unwalled}/`. At the top: {}{more}. `list.txt` beside `files/` lists every path with its size, as \
         does `{}`.",
        a.version,
        a.files.len(),
        size(a.bytes()),
        names.join(", "),
        listing(a)
    )
}

// The command that lists this very set: its card's id alone may name another project's.
fn listing(a: &Attachments) -> String {
    let project = a.project.as_str();
    if project == "--help" || a.card.as_str() == "--help" {
        let cmd = json!({"card.files": {"card": a.card, "project": project}}).to_string();
        return format!("mork ctl --json '{}'", cmd.replace('\'', r"'\''"));
    }
    let plain = !project.is_empty() && project.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b));
    let project = if plain { project.to_owned() } else { format!("'{}'", project.replace('\'', r"'\''")) };
    format!("mork ctl card.files {} --project {project}", a.card)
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
pub(crate) fn summary(state: &State, project: &ProjectId, id: &CardId) -> Value {
    let Some(a) = of_card(state, project, id) else { return Value::Null };
    let (names, more) = named(a.items.iter().map(|i| i.name.as_str()));
    let (folder, unwalled) = folders(id);
    json!({"version": a.version, "files": a.files.len(), "bytes": a.bytes(), "names": names, "more": more,
           "by": a.by.label(), "at_ms": a.at_ms, "folder": folder, "unwalled_folder": unwalled,
           "listing": listing(a)})
}

/// The files `card.files` lists: those of the project it names. With none, the card's its board names, or, when its
/// reader can't reach that project or it is on no board, those a card with this id has in a project the reader reaches.
pub fn listed<'s>(
    state: &'s State,
    (card, project): (&CardId, Option<&ProjectId>),
    reaches: impl Fn(&ProjectId) -> bool,
) -> Result<&'s Attachments, String> {
    if let Some(project) = project {
        if !reaches(project) {
            return Err(format!("{project}'s files are outside your project's reach"));
        }
        let set = of_card(state, project, card).or_else(|| of_card(state, project, &CardId::new(card.to_lowercase())));
        return set.ok_or_else(|| format!("{project} has no attachments of {card}"));
    }
    let bc = board_card(state, card);
    let id = bc.map_or(card, |b| &b.id);
    if let Some(b) = bc.filter(|b| reaches(&b.project)) {
        return of_card(state, &b.project, id).ok_or_else(|| format!("{id} has no attachments"));
    }
    let kept = state.attachments.values().find(|a| a.card == *id && !a.files.is_empty() && reaches(&a.project));
    kept.ok_or_else(|| match bc {
        Some(_) => format!("{id} is no card of your project's"),
        None => format!("no configured board holds {card}, or your project has no files of it"),
    })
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
    json!({"card": a.card, "project": a.project, "version": a.version, "count": a.files.len(), "files": files,
           "next": (next < a.files.len()).then_some(next)})
}

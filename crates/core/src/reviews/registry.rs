//! A container card's review keeps each finding as the folder its author wrote in its own clone (fac-1028). It is
//! numbered with the author's verdict, given to the foreman, and once accepted to the builder that fixes it.

mod brought;
mod text;

use mork_types::card::Card;
use mork_types::reply::{Finding, Role};
use mork_types::review::registry::{Entry, Given, Handed, HandedFolder, Numbered, Version};
use mork_types::review::{Raised, Review};
use mork_types::state::Agent;
use mork_types::{AgentKey, CardId};
use serde_json::Value;

pub use brought::{Folder, Found, Place};
pub(crate) use brought::{checked, together};
pub use text::{ACCEPT, TO_FIX, WRITE, finding, host_finding};
pub(crate) use text::{copied_to_host, section};

use crate::container::{clones, rounds};
use crate::messages::places::card_of;
use crate::post::Poster;
use crate::state::State;

/// Where a clone holds findings.
pub const FOLDER: &str = ".git/mork/findings";
/// In `FOLDER`: what the seat itself writes, a folder of any name for each finding.
pub const NEW: &str = "new";
/// In `FOLDER`: the numbered ones that Mork put there.
pub const EXISTING: &str = "existing";
/// What each folder holds: where the problem is, the problem and its proof.
pub const FINDING: &str = "finding.md";

/// What the folders that one turn brings out may come to, as `WRITE` tells their authors: each at most this many levels
/// deep, itself one, and all of them together this many files and folders, themselves too, and this many bytes.
pub const LEVELS: usize = 8;
pub const ENTRIES: usize = 1000;
pub const BYTES: u64 = 64 << 20;
/// The largest `finding.md`: its text goes into prompts.
pub const FINDING_MOST: usize = 64 << 10;

const FOREMAN: &str = "foreman";

// The review whose findings a seat writes, and the name it writes them under: its room foreman, or one of its reviewers.
fn writer<'a>(card: Option<&'a Card>, key: &'a AgentKey) -> Option<(&'a Card, &'a str)> {
    let rc = card.filter(|c| rounds::reviews(c))?;
    let name = key.as_str().strip_prefix(rc.id.as_str())?.strip_prefix('/')?;
    let reviewer = || crate::agents::children::role_of(name) == Some(Role::Reviewer);
    (name == FOREMAN || reviewer()).then_some((rc, name))
}

fn card<'a>(state: &'a State, a: &Agent) -> Option<&'a Card> {
    card_of(state, &a.place).and_then(|c| state.cards.get(&c))
}

/// Whether the turn's folders count with this reply: a verdict, or one that can't be read, whose faults go back with theirs.
pub fn brings(reply: &Value) -> bool {
    crate::agents::reply::read(reply).map_or(true, |r| brought::is_verdict(&r))
}

/// Whether the seat's `review-fail` names the findings it accepts.
pub(crate) fn accepts(state: &State, a: &Agent) -> bool {
    writer(card(state, a), &a.key).is_some_and(|(_, name)| name == FOREMAN)
}

// Verified fixed, declined, dropped or withdrawn: it changes no more, and one that came back is a new finding.
fn settled(review: &Review, n: u32) -> bool {
    review.raised.iter().any(|x| x.n == n && x.resolved)
}

/// Whether the host still needs the folders of an ended review's findings: a later run of a standalone one goes on with
/// those not settled.
pub fn unsettled(card: &Card) -> bool {
    let review = card.review.as_deref().filter(|_| super::gate::entry(card));
    review.is_some_and(|r| r.registry.entries.iter().any(|e| !settled(r, e.n)))
}

/// What the seat's next turn finds in its clone; none for a seat whose clone holds no findings.
pub fn handed(state: &State, a: &Agent) -> Option<Handed> {
    let card = card(state, a)?;
    let clone = clones::place(&card.project);
    if let Some((rc, name)) = writer(Some(card), &a.key) {
        let review = rc.review.as_deref()?;
        let folder = |e: &Entry| HandedFolder { n: e.n, hash: e.current.clone(), own: e.by == name };
        let shown = review.registry.entries.iter().filter(|e| shows(review, name, e));
        let own = review.registry.entries.iter().filter(|e| e.by == name);
        let numbered = own.filter_map(|e| {
            e.versions.first().map(|v| Numbered { n: e.n, name: e.name.clone(), hash: v.hash.clone() })
        });
        let (folders, numbered) = (shown.map(folder).collect(), numbered.collect());
        return Some(Handed { review: rc.id.clone(), clone, writes: true, folders, numbered });
    }
    if !clones::owns(card) || a.key != clones::builder(&card.id) {
        return None;
    }
    let of = |rc: &&Card| rounds::reviews(rc) && super::gate::reviewed_card_id(state, rc) == Some(&card.id);
    let mut all = state.cards.values().filter(of).map(|rc| (rc, given(rc))).collect::<Vec<_>>();
    // The one whose request came last has given some. With none open the list is empty, and what it was given before goes.
    let at = all.iter().position(|(_, folders)| !folders.is_empty()).unwrap_or(0);
    let (rc, folders) = (at < all.len()).then(|| all.swap_remove(at))?;
    Some(Handed { review: rc.id.clone(), clone, writes: false, folders, numbered: Vec::new() })
}

// The folders its builder was given that are still open. The host keeps those of a standalone review that ended, no other's.
fn given(rc: &Card) -> Vec<HandedFolder> {
    let Some(r) = rc.review.as_deref().filter(|_| rc.stage.is_live() || super::gate::entry(rc)) else {
        return Vec::new();
    };
    let open = r.registry.given.iter().filter(|g| !settled(r, g.n));
    open.map(|g| HandedFolder { n: g.n, hash: g.hash.clone(), own: false }).collect()
}

// The foreman has every finding, a reviewer its own alone.
fn shows(review: &Review, name: &str, e: &Entry) -> bool {
    (name == FOREMAN || e.by == name) && !settled(review, e.n)
}

/// A failed verdict of round `round` accepts these findings, by number, at the version their authors have now. Returns
/// each one's text with the numbers.
pub(super) fn accept(rc: &mut Card, round: u32, accepted: &[String]) -> (Vec<Finding>, Vec<u32>) {
    let (mut findings, mut numbers) = (Vec::new(), Vec::new());
    let Some(review) = rc.review.as_deref_mut() else { return (findings, numbers) };
    for n in accepted.iter().filter_map(|n| n.parse::<u32>().ok()) {
        let Some(e) = review.registry.entries.iter_mut().find(|e| e.n == n) else { continue };
        let Some(f) = e.finding().cloned() else { continue };
        e.accepted = Some(e.current.clone());
        match review.raised.iter_mut().find(|x| x.n == n) {
            Some(x) => super::verdict::reworded(x, &f),
            None => {
                let at = review.raised.partition_point(|x| x.n < n);
                review.raised.insert(at, super::verdict::new_raised(n, round, &e.by, &f));
            }
        }
        findings.push(f);
        numbers.push(n);
    }
    // A later version that the verdict left out isn't the finding: its author goes on from what its fixer has.
    for e in &mut review.registry.entries {
        if let Some(hash) = &e.accepted {
            e.current.clone_from(hash);
        }
    }
    (findings, numbers)
}

/// An open host finding that still needs a container finding folder, with the rounds that named it, newest first.
pub struct HostImport<'a> {
    pub raised: &'a Raised,
    /// Each `(round, pos, named_count)` where the finding was named, 1-based `pos`, newest round first.
    pub rounds: Vec<(u32, usize, usize)>,
}

/// Open host findings of a container review that do not yet have container finding folders.
pub fn host_to_import(card: &Card) -> Vec<HostImport<'_>> {
    let Some(r) = card.review.as_deref().filter(|_| rounds::reviews(card)) else { return Vec::new() };
    r.open_findings()
        .filter(|x| r.registry.entry(x.n).is_none())
        .map(|raised| {
            let mut rounds: Vec<(u32, usize, usize)> = r
                .rounds
                .iter()
                .rev()
                .filter_map(|round| {
                    round.named.iter().position(|n| *n == raised.n).map(|i| (round.n, i + 1, round.named.len()))
                })
                .collect();
            if rounds.is_empty() {
                rounds.push((raised.round, 1, 0));
            }
            HostImport { raised, rounds }
        })
        .collect()
}

/// Records folders built from open host findings when a review moves into containers, keeping their original numbers.
pub(crate) fn import_host(rc: &mut Card, imported: &[(u32, String)]) -> bool {
    if imported.is_empty() || !rounds::reviews(rc) {
        return false;
    }
    let Some(review) = rc.review.as_deref_mut() else { return false };
    let mut changed = false;
    for (n, hash) in imported {
        if review.registry.entry(*n).is_some() {
            continue;
        }
        let Some(x) = review.raised.iter().find(|x| x.n == *n && !x.resolved) else { continue };
        let (_, finding) = text::host_finding(x);
        let version = Version { hash: hash.clone(), round: x.round, finding };
        let entry = Entry {
            n: x.n,
            by: x.by.clone(),
            name: String::new(),
            versions: vec![version],
            current: hash.clone(),
            accepted: Some(hash.clone()),
        };
        let at = review.registry.entries.partition_point(|e| e.n < x.n);
        review.registry.entries.insert(at, entry);
        changed = true;
    }
    changed
}

/// The open accepted findings of a container review, by number and content hash.
pub fn open_accepted(card: &Card) -> Vec<Given> {
    card.review.as_deref().map(open_accepted_of).unwrap_or_default()
}

fn open_accepted_of(r: &Review) -> Vec<Given> {
    let open = r.registry.entries.iter().filter(|e| !settled(r, e.n));
    open.filter_map(|e| e.accepted.clone().map(|hash| Given { n: e.n, hash })).collect()
}

/// The reviewed card's builder is asked for fixes: from its next turn on, it has every accepted finding still open. Each
/// review numbers its own, so they take the place of those that another review of the card gave it.
pub(crate) fn give(p: &mut Poster<'_>, review: &CardId) {
    let Some(mut rc) = p.card(review).filter(rounds::reviews) else { return };
    let of = super::gate::reviewed_card_id(p.state, &rc).cloned();
    let Some(r) = rc.review.as_deref_mut() else { return };
    r.registry.given = open_accepted_of(r);
    let replaces = of.filter(|_| !r.registry.given.is_empty());
    p.put_card(rc);
    let Some(of) = replaces else { return };
    let theirs = |c: &&Card| c.id != *review && super::gate::reviewed_card_id(p.state, c) == Some(&of);
    let others: Vec<CardId> = p.state.cards.values().filter(theirs).map(|c| c.id.clone()).collect();
    for mut other in others.iter().filter_map(|id| p.card(id)).collect::<Vec<_>>() {
        let Some(r) = other.review.as_deref_mut().filter(|r| !r.registry.given.is_empty()) else { continue };
        r.registry.given.clear();
        p.put_card(other);
    }
}

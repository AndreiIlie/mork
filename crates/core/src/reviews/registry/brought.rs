// What a review seat's verdict brings: the folders of its clone, as the host read and stored them at its turn's end, and
// what its reply says of them. They are checked as one, and recorded only with a reply that is accepted.

use std::collections::BTreeMap;
use std::fmt;

use mork_types::CardId;
use mork_types::reply::{Finding, Outcome, Reply};
use mork_types::review::Review;
use mork_types::review::registry::{Entry, Handed, HandedFolder, Registry, Version};
use mork_types::state::Job;
use serde_json::json;

use super::{EXISTING, FOREMAN, NEW, settled, writer};
use crate::messages::places::{self, Who};
use crate::post::Poster;

/// Where a folder stands in its seat's clone, under `FOLDER`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Place {
    New(String),
    Existing(u32),
    /// Something that is neither, by its path.
    Stray(String),
}

impl fmt::Display for Place {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::New(name) => write!(f, "`{NEW}/{name}`"),
            Self::Existing(n) => write!(f, "`{EXISTING}/{n}`"),
            Self::Stray(path) => write!(f, "`{path}`"),
        }
    }
}

/// What the host made of a folder that a turn's end brought out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Found {
    /// The host keeps it, under its content's hash.
    Kept { hash: String, finding: Finding },
    /// It goes back to its author, for this reason.
    Faulty(String),
    /// Another author's, no longer as the seat was handed it: the paths that differ.
    Altered(Vec<String>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Folder {
    pub place: Place,
    pub found: Found,
}

const TEXT: &str = "`findings` is empty in this review: write each finding as a folder under `.git/mork/findings/new/`";
// How many faults a refusal lists.
const LISTED: usize = 20;
const NOT_YOURS: &str = "`accepted` is only for the `review-fail` of a container card's review foreman: leave it empty";

/// What a verdict of the round under way records, once its reply is accepted.
pub(crate) struct Brought {
    card: CardId,
    by: String,
    round: u32,
    registry: Registry,
    // Numbered or revised by this turn.
    new: Vec<u32>,
    revised: Vec<u32>,
    // What the foreman's verdict accepts.
    accepted: Vec<u32>,
    settled: Vec<u32>,
}

/// Checks what a seat's turn brought and what its reply says of findings; none unless that is a verdict of the round
/// under way. A reply that doesn't parse, `reply` none, has its folders checked too: a turn's faults go back together.
pub(crate) fn checked(
    p: &Poster<'_>,
    who: &Who,
    job: &Job,
    reply: Option<&Reply>,
    folders: &[Folder],
) -> Result<Option<Brought>, Vec<String>> {
    let card = places::card_of(p.state, &who.place).and_then(|c| p.card(&c));
    let named = reply.map_or(&[][..], |r| &r.accepted);
    let failed = reply.is_some_and(|r| r.outcome == Outcome::ReviewFail);
    let Some((rc, by)) = writer(card.as_ref(), &who.key) else {
        return if named.is_empty() { Ok(None) } else { Err(vec![NOT_YOURS.into()]) };
    };
    let mut faults = Vec::new();
    if reply.is_some_and(|r| !r.findings.is_empty()) {
        faults.push(TEXT.to_owned());
    }
    if !named.is_empty() && !(failed && by == FOREMAN) {
        faults.push(NOT_YOURS.to_owned());
    }
    let round = crate::agents::children::reported_round(rc, job).filter(|_| reply.is_none_or(is_verdict));
    if let Some((review, round)) = rc.review.as_deref().zip(round) {
        let mut b = Brought {
            card: rc.id.clone(),
            by: by.to_owned(),
            round,
            registry: review.registry.clone(),
            new: Vec::new(),
            revised: Vec::new(),
            accepted: Vec::new(),
            settled: review.raised.iter().filter(|x| x.resolved).map(|x| x.n).collect(),
        };
        let altered = b.take(review, folders, &mut faults);
        if failed && by == FOREMAN {
            let start = Start { had: handed_to(job), folders, altered };
            b.accepted = b.named(named, &start, &mut faults);
        }
        if faults.is_empty() {
            return Ok(Some(b));
        }
    }
    if faults.is_empty() { Ok(None) } else { Err(faults) }
}

// What the turn began with, and what its folders showed.
struct Start<'a> {
    had: Vec<HandedFolder>,
    folders: &'a [Folder],
    altered: BTreeMap<u32, &'a [String]>,
}

fn handed_to(job: &Job) -> Vec<HandedFolder> {
    let list = job.io_files.get(Handed::FILE).and_then(|s| serde_json::from_str::<Handed>(s).ok());
    list.map(|h| h.folders).unwrap_or_default()
}

pub(super) fn is_verdict(r: &Reply) -> bool {
    matches!(r.outcome, Outcome::ReviewPass | Outcome::ReviewFail)
}

/// Joins what a reply's own checks and its folders' found: one refusal names every fault, as a turn gets one correction.
pub(crate) fn together<T>(
    reply: Result<T, String>,
    brought: Result<Option<Brought>, Vec<String>>,
) -> Result<(T, Option<Brought>), String> {
    let (first, faults) = match (reply, brought) {
        (Ok(r), Ok(b)) => return Ok((r, b)),
        (Err(why), Ok(_)) => return Err(why),
        (Ok(_), Err(faults)) => (None, faults),
        (Err(why), Err(faults)) => (Some(why), faults),
    };
    let faults: Vec<String> = first.into_iter().chain(faults).collect();
    if let [one] = faults.as_slice() {
        return Err(one.clone());
    }
    let more = faults.len().saturating_sub(LISTED);
    let more = if more > 0 { format!("\n- and {more} more") } else { String::new() };
    Err(format!(
        "{} things in it and in your clone's `{}/` need a correction, and nothing of either was recorded:\n- {}{more}",
        faults.len(),
        super::FOLDER,
        faults.iter().take(LISTED).map(String::as_str).collect::<Vec<_>>().join("\n- ")
    ))
}

impl Brought {
    // Numbers the new folders and takes the seat's revised ones; returns what it changed of others'.
    fn take<'a>(
        &mut self,
        review: &Review,
        folders: &'a [Folder],
        faults: &mut Vec<String>,
    ) -> BTreeMap<u32, &'a [String]> {
        let mut altered = BTreeMap::new();
        for Folder { place, found } in folders {
            // What became settled while its author worked on it is done with, whatever state it was left in.
            if matches!(place, Place::Existing(n) if settled(review, *n)) {
                continue;
            }
            match (place, found) {
                (_, Found::Faulty(why)) => faults.push(format!("{place}: {why}")),
                (Place::Existing(n), Found::Altered(paths)) => drop(altered.insert(*n, paths.as_slice())),
                (Place::New(name), Found::Kept { hash, finding }) => self.number(name, hash, finding),
                (Place::Existing(n), Found::Kept { hash, finding }) => self.revise(*n, hash, finding),
                (Place::New(_) | Place::Stray(_), Found::Altered(_)) | (Place::Stray(_), Found::Kept { .. }) => {}
            }
        }
        altered
    }

    fn version(&self, hash: &str, finding: &Finding) -> Version {
        Version { hash: hash.to_owned(), round: self.round, finding: finding.clone() }
    }

    fn number(&mut self, name: &str, hash: &str, finding: &Finding) {
        let n = self.registry.entries.last().map_or(1, |e| e.n + 1);
        let versions = vec![self.version(hash, finding)];
        let (by, name, current) = (self.by.clone(), name.to_owned(), hash.to_owned());
        self.registry.entries.push(Entry { n, by, name, versions, current, accepted: None });
        self.new.push(n);
    }

    fn revise(&mut self, n: u32, hash: &str, finding: &Finding) {
        let version = self.version(hash, finding);
        let own = |e: &&mut Entry| e.n == n && e.by == self.by && e.current != hash;
        let Some(e) = self.registry.entries.iter_mut().find(own) else { return };
        // Taken back to an earlier version, it is that one again.
        if !e.versions.iter().any(|v| v.hash == hash) {
            e.versions.push(version);
        }
        hash.clone_into(&mut e.current);
        self.revised.push(n);
    }

    // The numbers that the foreman's verdict names, each once.
    fn named(&self, names: &[String], start: &Start<'_>, faults: &mut Vec<String>) -> Vec<u32> {
        let mut out = Vec::new();
        for name in names {
            match self.number_of(name, start) {
                Ok(n) if out.contains(&n) => {}
                Ok(n) => out.push(n),
                Err(why) => faults.push(format!("`accepted` names `{name}`: {why}")),
            }
        }
        out
    }

    fn number_of(&self, name: &str, start: &Start<'_>) -> Result<u32, String> {
        if let Some(folder) = name.strip_prefix(NEW).and_then(|f| f.strip_prefix('/')) {
            return self.folder_of(folder, start);
        }
        let n: u32 = name.strip_prefix('#').unwrap_or(name).parse().map_err(|_| {
            "name a finding by its number, or a folder of yours that has none yet as `new/<name>`".to_owned()
        })?;
        let e = self.registry.entry(n).filter(|_| !self.new.contains(&n));
        let e = e.ok_or("no finding has that number")?;
        if self.settled.contains(&n) {
            return Err("it is settled, and a finding that came back is a new folder under `new/`".into());
        }
        if e.by == self.by {
            return Ok(n);
        }
        match start.had.iter().find(|f| f.n == n) {
            None => Err(format!("{} raised it after this turn began: read it first", e.by)),
            Some(had) if had.hash != e.current => {
                Err(format!("{} revised it after this turn began: read the new version first", e.by))
            }
            Some(_) => start.altered.get(&n).map_or(Ok(n), |paths| Err(changed(e, paths))),
        }
    }

    fn folder_of(&self, folder: &str, start: &Start<'_>) -> Result<u32, String> {
        let numbered = |of: &[u32]| self.registry.entries.iter().find(|e| of.contains(&e.n) && e.name == folder);
        if let Some(e) = numbered(&self.new) {
            return Ok(e.n);
        }
        let here = |f: &Folder| matches!(&f.place, Place::New(name) if name == folder);
        if start.folders.iter().any(here) {
            return Err("that folder has to be corrected first".into());
        }
        let before = self.registry.entries.iter().rev().find(|e| e.by == self.by && e.name == folder);
        Err(before.map_or_else(
            || "your clone has no such folder".to_owned(),
            |e| format!("that folder has a number by now, {}", e.n),
        ))
    }

    /// Fills the reply's `findings`, which its seat left empty: a reviewer's with what it raised or revised in this round
    /// and what of its own is still open, the foreman's with what its verdict accepts, now all by number.
    pub(crate) fn fill(&self, r: &mut Reply) {
        r.accepted = self.accepted.iter().map(u32::to_string).collect();
        let failed = r.outcome == Outcome::ReviewFail;
        let listed: Vec<(&Entry, String)> = if self.by == FOREMAN {
            let entry = |n: &u32| self.registry.entry(*n);
            let by = |e: &Entry| if e.by == FOREMAN { String::new() } else { format!("[{}] ", e.by) };
            self.accepted.iter().filter_map(entry).map(|e| (e, format!("{}#{}", by(e), e.n))).collect()
        } else {
            let own = self.registry.entries.iter().filter(|e| e.by == self.by && !self.settled.contains(&e.n));
            own.filter_map(|e| Some((e, format!("#{} ({})", e.n, self.state_of(e, failed)?)))).collect()
        };
        r.findings = listed
            .into_iter()
            .filter_map(|(e, lead)| {
                let f = e.finding()?;
                Some(Finding { summary: format!("{lead} {}", f.summary), ..f.clone() })
            })
            .collect();
    }

    // What a reviewer's verdict says of a finding of its own; none for one it has nothing to say of. A repeated failure in
    // the same round lists again what the round raised.
    fn state_of(&self, e: &Entry, failed: bool) -> Option<&'static str> {
        let since = |v: Option<&Version>| failed && v.is_some_and(|v| v.round == self.round);
        let new = self.new.contains(&e.n) || since(e.versions.first());
        let current = e.versions.iter().find(|v| v.hash == e.current);
        if self.revised.contains(&e.n) || (since(current) && !new) {
            Some("revised")
        } else if new {
            Some("new")
        } else {
            (failed && e.accepted.is_some()).then_some("still open")
        }
    }

    /// Records it on the review's card.
    pub(crate) fn record(self, p: &mut Poster<'_>) {
        if let Some(mut rc) = p.card(&self.card)
            && let Some(review) = rc.review.as_deref_mut()
            && review.registry != self.registry
        {
            review.registry = self.registry;
            p.put_card(rc);
            let data = json!({"n": self.round, "by": self.by, "new": self.new, "revised": self.revised});
            p.journal("review.collected", Some(self.card.as_str()), data);
        }
    }
}

fn changed(e: &Entry, paths: &[String]) -> String {
    let what = if paths.is_empty() { String::new() } else { format!(" (`{}`)", paths.join("`, `")) };
    format!(
        "you changed your copy of it{what}, and only {0} changes it. Mork puts {0}'s latest version back for your next turn: accept that one, or ask {0} to revise it",
        e.by
    )
}

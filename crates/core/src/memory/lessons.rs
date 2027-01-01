use mork_types::CardId;
use mork_types::config::Config;
use mork_types::memory::{Content, Edit, FileRow, GENERAL, MemoryFile, MemoryView, Tally, key};
use mork_types::state::Sender;
use serde_json::{Value, json};

use crate::decide::{Ctx, Decision, Intent};
use crate::post::Poster;
use crate::state::{Change, State};

const NAME_MAX: usize = 64;
const DESCRIPTION_MAX: usize = 160;
const TEXT_MAX: usize = 4096;
const NEW_FILES_WAKE: usize = 10;

pub(super) struct Written<'a> {
    pub(super) memory: &'a str,
    pub(super) name: &'a str,
    pub(super) description: &'a str,
    pub(super) text: &'a str,
    pub(super) new: bool,
}

pub(super) fn known(memory: &str, ctx: Ctx<'_>) -> Result<(), String> {
    let project = ctx.config.projects.keys().any(|p| p.as_str() == memory);
    match (memory == GENERAL, project) {
        (true, true) => Err(format!("a project is called `{GENERAL}`, as the general memory is: rename it")),
        (true, false) | (false, true) => Ok(()),
        (false, false) => Err(format!("no memory `{memory}`: it is `{GENERAL}`, or a project's name")),
    }
}

pub(super) fn found<'a>(state: &'a State, memory: &str, name: &str, ctx: Ctx<'_>) -> Result<&'a MemoryFile, String> {
    known(memory, ctx)?;
    state.memory_files.get(&key(memory, name)).ok_or_else(|| format!("no file `{name}` in memory `{memory}`"))
}

fn tally_of(state: &State, memory: &str) -> Tally {
    state.memory_tallies.get(memory).cloned().unwrap_or_else(|| Tally { memory: memory.into(), ..Tally::default() })
}

fn tallied(state: &State, memory: &str, count: impl FnOnce(&mut Tally)) -> Change {
    let mut t = tally_of(state, memory);
    count(&mut t);
    Change::PutMemoryTally(t)
}

/// The operator's send of a memory to review (fac-610): its tally takes the time.
pub(crate) fn reviewed(state: &State, memory: &str, now: i64) -> Change {
    tallied(state, memory, |t| t.reviewed_ms = Some(now))
}

fn held(state: &State) -> Vec<&str> {
    let mut memories: Vec<&str> = state.memory_tallies.keys().map(String::as_str).collect();
    memories.extend(state.memory_files.values().map(|f| f.memory.as_str()));
    memories.sort_unstable();
    memories.dedup();
    memories
}

/// Only a seat's read is counted: an orchestrator's or the operator's gets the text and changes nothing (fac-598).
pub(super) fn read(state: &State, from: &Sender, f: &MemoryFile, now: i64) -> Decision {
    let mut d = Decision::ok(json!({"memory.read": {
        "memory": f.memory, "name": f.name, "description": f.description,
        "writer": f.writer, "origin": f.origin, "written_ms": f.written_ms, "text": f.text,
    }}));
    if matches!(from, Sender::Agent(_)) {
        let mut next = f.clone();
        next.reads += 1;
        next.last_read_ms = Some(now);
        d.journal("memory.read", None, json!({"memory": f.memory, "name": f.name}));
        d.changes.push(Change::PutMemoryFile(Box::new(next)));
        d.changes.push(tallied(state, &f.memory, |t| t.read += 1));
    }
    d
}

pub(super) fn write(state: &State, from: &Sender, w: Written<'_>, ctx: Ctx<'_>) -> Result<Decision, String> {
    checked(&w)?;
    let after = Some(Content { description: w.description.trim().into(), text: w.text.into() });
    super::staged::change(state, from, w.memory, Edit { name: w.name.into(), after }, w.new, ctx)
}

fn checked(w: &Written<'_>) -> Result<(), String> {
    let slug = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-';
    if w.name.is_empty() || w.name.len() > NAME_MAX || !w.name.chars().all(slug) {
        return Err(format!("a file's name is a slug of lowercase letters, digits and `-`, {NAME_MAX} at most"));
    }
    let description = w.description.trim();
    if description.is_empty() || description.chars().count() > DESCRIPTION_MAX || description.contains('\n') {
        return Err(format!("a file's description is one line of {DESCRIPTION_MAX} characters at most"));
    }
    if w.text.trim().is_empty() || w.text.len() > TEXT_MAX {
        return Err(format!("a file's text is {TEXT_MAX} bytes at most, and not empty"));
    }
    Ok(())
}

// A card can commit several edits in one decision. Its later diffs and counters include the earlier ones.
fn current_file<'a>(p: &'a Poster<'_>, memory: &str, name: &str) -> Option<&'a MemoryFile> {
    let key = key(memory, name);
    for change in p.other.iter().rev() {
        if let Change::PutMemoryFile(f) = change
            && f.memory == memory
            && f.name == name
        {
            return Some(f);
        }
        if let Change::RemoveMemoryFile { key: k } = change
            && *k == key
        {
            return None;
        }
    }
    p.state.memory_files.get(&key)
}

fn current_tally(p: &Poster<'_>, memory: &str) -> Tally {
    for change in p.other.iter().rev() {
        if let Change::PutMemoryTally(t) = change
            && t.memory == memory
        {
            return t.clone();
        }
    }
    tally_of(p.state, memory)
}

pub(super) fn apply(p: &mut Poster<'_>, memory: &str, edit: &Edit, by: &Sender, card: Option<&CardId>) -> bool {
    let old = current_file(p, memory, &edit.name);
    let created = old.is_none();
    let label = by.label();
    let before = old.map(|f| Content { description: f.description.clone(), text: f.text.clone() });
    let mut data = json!({"memory": memory, "name": edit.name, "by": label, "before": before, "after": edit.after});
    let mut tally = current_tally(p, memory);
    let (kind, change) = if let Some(content) = &edit.after {
        let f = MemoryFile {
            memory: memory.into(),
            name: edit.name.clone(),
            description: content.description.clone(),
            text: content.text.clone(),
            origin: old.map_or(&label, |f| &f.origin).clone(),
            writer: label,
            written_ms: p.now,
            reads: old.map_or(0, |f| f.reads),
            last_read_ms: old.and_then(|f| f.last_read_ms),
        };
        tally.written += 1;
        ("memory.write", Change::PutMemoryFile(Box::new(f)))
    } else if let Some(f) = old {
        data["why"] = json!("deleted");
        tally.deleted += 1;
        tally.new_files.retain(|name| *name != edit.name);
        ("memory.delete", Change::RemoveMemoryFile { key: f.key() })
    } else {
        return false;
    };
    if created {
        count_new(p, &mut tally, &edit.name, by);
    }
    p.other.push(change);
    p.other.push(Change::PutMemoryTally(tally));
    p.journal(kind, card.map(CardId::as_str), data);
    super::staged::mark(p, memory, &edit.name);
    true
}

// Ten new files wake the project's orchestrator once, and the count starts again. `general` has no project to wake.
fn count_new(p: &mut Poster<'_>, tally: &mut Tally, name: &str, by: &Sender) {
    if tally.memory == GENERAL || !matches!(by, Sender::Agent(_)) {
        return;
    }
    tally.new_files.push(name.into());
    if tally.new_files.len() >= NEW_FILES_WAKE {
        let text = crate::messages::wakes::new_memories(tally.new_files.len(), &tally.memory);
        tally.new_files.clear();
        p.intent(Intent::Wake { project: tally.memory.as_str().into(), text });
    }
}

// `memory.stats`: each memory's counts and files, or `only`'s; a file's writer, times and reads only when `full`.
pub(super) fn stats(state: &State, only: Option<&str>, config: &Config, full: bool) -> Value {
    let order: Vec<&str> = std::iter::once(GENERAL).chain(config.ordered_projects().map(|p| p.as_str())).collect();
    let mut memories = held(state);
    memories.sort_by_key(|m| order.iter().position(|p| p == m).unwrap_or(usize::MAX));
    let listed: Vec<Value> = memories
        .into_iter()
        .filter(|m| only.is_none_or(|o| o == *m))
        .map(|m| {
            let t = tally_of(state, m);
            let files: Vec<Value> = state
                .memory_files
                .values()
                .filter(|f| f.memory == m)
                .map(|f| {
                    if !full {
                        return json!(super::search::file_row(f, false));
                    }
                    json!({"name": f.name, "description": f.description, "writer": f.writer, "origin": f.origin,
                           "written_ms": f.written_ms, "reads": f.reads, "last_read_ms": f.last_read_ms})
                })
                .collect();
            json!({"memory": m, "written": t.written, "read": t.read, "deleted": t.deleted,
                   "reviewed_ms": t.reviewed_ms, "files": files})
        })
        .collect();
    json!({"memory.stats": {"memories": listed}})
}

/// Lists `general`, then projects in config order, then memories of removed projects. Listing them records no reads.
pub fn view(state: &State, offset_min: i32, ctx: Ctx<'_>) -> Vec<MemoryView> {
    let mut memories: Vec<&str> = vec![GENERAL];
    memories.extend(ctx.config.ordered_projects().map(|p| p.as_str()).filter(|p| *p != GENERAL));
    let mut gone = held(state);
    gone.retain(|m| !memories.contains(m));
    memories.extend(gone);
    memories.into_iter().map(|m| memory_view(state, m, offset_min)).collect()
}

fn memory_view(state: &State, memory: &str, offset_min: i32) -> MemoryView {
    let files = state
        .memory_files
        .values()
        .filter(|f| f.memory == memory)
        .map(|f| FileRow {
            name: f.name.clone(),
            description: f.description.clone(),
            reads: f.reads,
            last_read_ms: f.last_read_ms,
        })
        .collect();
    let tally = tally_of(state, memory);
    let reviewed = tally.reviewed_ms.map(|at| {
        let local = at.saturating_add(i64::from(offset_min) * 60_000);
        let (y, mo, d, ..) = crate::state::names::civil_from_ms(local);
        format!("{d:02}.{mo:02}.{y:04}")
    });
    MemoryView { tally, reviewed, files }
}

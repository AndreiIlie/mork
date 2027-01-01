//! Look-back report cards have no board file; each run owns its range until its completion advances the cursor.

use std::collections::BTreeMap;

use mork_types::card::{Card, Mode, Stage};
use mork_types::decisions::is_withdrawal;
use mork_types::lookback::{Attempt, Baseline, Counts, Cursor, Read, Run, Trigger};
use mork_types::reply::{Outcome, Reply, Role};
use mork_types::{CardId, ProjectId, Sha};
use serde_json::json;

use crate::agents::choice::{self, Why};
use crate::agents::foremen;
use crate::board::notes::split;
use crate::board::writes::written_note;
use crate::decide::{Ctx, Decision};
use crate::messages::places::{self, Who};
use crate::post::Poster;
use crate::state::{Change, State};
use mork_types::choice::{Difficulty, Unrated};

const WEEK_MS: i64 = 7 * 86_400_000;

/// The journal kind of a completed look-back.
pub const DONE_EVENT: &str = "lookback.done";
/// The journal kind of a look-back that ended unfinished, or was dismissed and consumed a Deep sweep unlock.
pub const DISMISSED_EVENT: &str = "lookback.dismissed";

pub(crate) fn automatic(card: &Card) -> bool {
    card.lookback.as_ref().is_some_and(|r| r.trigger == Trigger::Auto)
}

/// A project's next look-back card, numbered from 1 over its cards loaded or not: each has a room of its own.
pub fn next_id(state: &State, project: &str) -> CardId {
    let prefix = format!("lookback-{project}-");
    let taken = state.cards.keys().chain(state.unloaded.cards.keys());
    let top = taken.filter_map(|id| id.as_str().strip_prefix(&prefix)?.parse::<u64>().ok()).max().unwrap_or(0);
    CardId::new(format!("{prefix}{}", top + 1))
}

/// The project's live look-back ID and read, including reports started under the old IDs.
pub fn live<'a>(state: &'a State, project: &ProjectId) -> Option<(&'a CardId, Read)> {
    state
        .cards
        .values()
        .filter(|c| c.project == *project && c.stage.is_live())
        .find_map(|c| c.lookback.as_ref().map(|run| (&c.id, run.read)))
}

/// Starts a report on the next fetched base in a card of its own, refusing a second live read of the same project.
pub(super) fn start(state: &State, project: &ProjectId, read: Option<&str>, ctx: Ctx<'_>) -> Decision {
    let name = read.unwrap_or(Read::Pulse.spec().name);
    let Some(read) = Read::named(name) else {
        return Decision::refused(format!("unknown look-back read `{name}`"));
    };
    if !ctx.config.projects.contains_key(project) {
        return Decision::refused(format!("no project `{project}`"));
    }
    if let Some((id, _)) = live(state, project) {
        return Decision::refused(format!("{id} is still running"));
    }
    let mut p = Poster::for_ctx(state, ctx);
    let id = match begin(&mut p, project, read, Start::Manual, ctx) {
        Ok(id) => id,
        Err(e) => return Decision::refused(e),
    };
    let mut d = Decision::ok(json!({"lookback": {"card": id}}));
    p.finish(&mut d);
    d
}

pub(super) enum Start<'a> {
    Manual,
    Scheduled(&'a str),
    Auto(&'a super::trigger::Headroom, &'a super::trigger::Progress),
}

pub(super) fn begin(
    p: &mut Poster<'_>,
    project: &ProjectId,
    read: Read,
    start: Start<'_>,
    ctx: Ctx<'_>,
) -> Result<CardId, String> {
    let state = p.state;
    let id = next_id(state, project.as_str());
    let title = format!("{} on {project}", read.spec().button);
    let mut c = Card::new(id.clone(), project.as_str(), &title, Mode::Report, 1, ctx.now);
    let trigger = match start {
        Start::Manual => Trigger::Manual,
        Start::Scheduled(_) => Trigger::Scheduled,
        Start::Auto(..) => Trigger::Auto,
    };
    let mut window = window(state, project, read, trigger, ctx.now);
    if let Start::Auto(quota, _) = &start {
        window.pool = Some(quota.pool.clone());
    }
    c.description = description(&window, ctx.now);
    c.lookback = Some(window);
    c.first_seq = p.next_seq;
    p.put_card(c.clone());
    p.touch_place(id.as_str());
    let mut data = json!({"run": 1, "mode": "report", "trigger": trigger});
    let mut foreman = foremen::foreman(&id, false);
    let kind = match read {
        Read::Pulse => Unrated::Pulse,
        Read::DeepSweep => Unrated::DeepSweep,
        Read::Dream => Unrated::Dream,
    };
    foreman.difficulty = ctx.scores.fixed(kind).map(Difficulty::Bare);
    let chosen = choice::assign(p, &mut foreman, Why::Start, None, ctx);
    match start {
        Start::Manual => chosen?,
        Start::Scheduled(met) => data["threshold"] = json!(met),
        Start::Auto(quota, progress) => {
            data["pool"] = json!(quota.pool);
            data["spare"] = json!(quota.spare);
            progress.record(&mut data, Some(quota.spare));
        }
    }
    foremen::start_foreman(p, &c, foreman);
    p.journal("card.start", Some(id.as_str()), data);
    p.fetch(project.as_str());
    Ok(id)
}

fn previous<'a>(state: &'a State, project: &ProjectId, read: Read) -> Option<&'a Cursor> {
    state.lookbacks.get(project)?.get(&read)
}

/// The pass's reported runs since its last completed one that left something unread, oldest first.
pub fn unfinished<'a>(state: &'a State, project: &ProjectId, read: Read) -> &'a [Attempt] {
    state.baselines.get(&(project.clone(), read)).map_or(&[], |b| &b.unfinished)
}

pub(super) fn counts(state: &State, project: &ProjectId) -> Counts {
    Counts {
        landings: state.landings.get(project).copied().unwrap_or_default(),
        memory_edits: state.memory_tallies.get(project.as_str()).map_or(0, |t| t.written + t.deleted),
        note: state.notes_last,
    }
}

fn window(state: &State, project: &ProjectId, read: Read, trigger: Trigger, now: i64) -> Run {
    let mut run = Run {
        read,
        from: None,
        since_ms: None,
        ended_since_ms: None,
        through: None,
        inputs: None,
        trigger,
        pool: None,
        at_start: Some(counts(state, project)),
        own_edits: 0,
        changed: Default::default(),
        unread: Vec::new(),
    };
    // Before a first completion the cutoffs count back from now, so only the first attempt still holds the range.
    if let Some(first) = unfinished(state, project, read).first() {
        run.from = first.from.clone();
        (run.since_ms, run.ended_since_ms) = (first.since_ms, first.ended_since_ms);
        return run;
    }
    if read == Read::Pulse {
        let last = previous(state, project, read);
        let week_ago = now.saturating_sub(WEEK_MS);
        run.from = last.and_then(|c| c.commit.clone());
        run.since_ms = run.from.is_none().then_some(week_ago);
        run.ended_since_ms = Some(last.and_then(|c| c.started_ms).unwrap_or(week_ago));
    }
    if read == Read::Dream {
        let last = previous(state, project, read).and_then(|c| c.started_ms);
        run.since_ms = Some(last.unwrap_or(now.saturating_sub(WEEK_MS)));
    }
    run
}

/// Each of these cards' withdrawal notes as its board holds them now, newest first: Dream reads them as corrections.
pub fn withdrawals(state: &State, project: &ProjectId, cards: &[CardId]) -> BTreeMap<CardId, Vec<String>> {
    // One pass over the recorded board writes serves every card, as a Dream window can hold many.
    let records: Vec<_> =
        state.actions.values().filter_map(written_note).filter(|(p, _)| *p == project).map(|(_, w)| w).collect();
    let one = |id: &CardId| {
        let board = state.board.get(id)?;
        let mine: Vec<_> = records.iter().filter(|w| w.of(&board.file)).cloned().collect();
        let lines: Vec<&str> = board.description.lines().collect();
        let notes = split(&lines, &mine).notes.into_iter().filter(|n| is_withdrawal(n));
        Some((id.clone(), notes.collect()))
    };
    cards.iter().filter_map(one).collect()
}

/// Pins the report's read to the commit selected for its clone, independently of later base refreshes.
pub fn fetched(card: &mut Card, tip: &Sha) {
    let Some(run) = card.lookback.as_mut().filter(|r| r.through.is_none()) else { return };
    run.through = Some(tip.clone());
    card.description = description(run, card.started_ms);
}

/// Whether a look-back's inputs are still to be written.
pub fn unprepared(card: &Card) -> bool {
    card.stage.is_live() && card.lookback.as_ref().is_some_and(|r| r.inputs.is_none())
}

/// The inputs of a look-back were written, once for all its seats, which read them at `inputs`.
pub(crate) fn prepared(state: &State, card: &CardId, from: Option<&Sha>, inputs: &str, ctx: Ctx<'_>) -> Decision {
    let mut d = Decision::default();
    let Some(mut c) = state.cards.get(card).filter(|c| unprepared(c)).cloned() else { return d };
    if let Some(run) = c.lookback.as_mut() {
        if from.is_some() {
            run.from = from.cloned();
        }
        run.inputs = Some(inputs.to_owned());
        c.description = description(run, c.started_ms);
    }
    let mut p = Poster::for_ctx(state, ctx);
    p.put_card(c);
    p.finish(&mut d);
    d
}

/// Checks that a `report-ready` that can end a look-back says what was left unread.
pub(crate) fn unread_given(p: &Poster<'_>, who: &Who, r: &Reply) -> Result<(), String> {
    let card = places::card_of(p.state, &who.place).and_then(|c| p.card(&c));
    let reports = who.role == Role::Foreman && r.outcome == Outcome::ReportReady;
    if !reports || !card.is_some_and(|c| c.stage == Stage::Report && c.lookback.is_some()) {
        return Ok(());
    }
    match &r.unread {
        None => Err("a look-back's `report-ready` lists in `unread` what the run was given and nobody has read yet, \
                     or gives an empty list when nothing is left"
            .into()),
        Some(left) if left.iter().any(String::is_empty) => {
            Err("an item of `unread` is blank: name what was left, or give an empty list when nothing is".into())
        }
        Some(_) => Ok(()),
    }
}

/// A look-back ended before its report: an engine-started one resets what starts it.
pub(super) fn dismissed(p: &mut Poster<'_>, card: &Card) {
    if let Some(run) = card.lookback.as_ref().filter(|r| r.trigger != Trigger::Manual) {
        rearm(p, card, run, unfinished(p.state, &card.project, run.read).to_vec());
        if update_sweep_progress(p, &card.project, DISMISSED_EVENT, run.read) {
            p.journal(DISMISSED_EVENT, Some(card.id.as_str()), json!({"project": card.project, "read": run.read}));
        }
    }
}

/// A reported look-back ends: it completes only when its foreman left nothing unread.
pub(super) fn reported(p: &mut Poster<'_>, card: &Card) {
    let Some(run) = card.lookback.as_ref() else { return };
    if run.unread.is_empty() {
        completed(p, card, run);
        return;
    }
    let mut attempts = unfinished(p.state, &card.project, run.read).to_vec();
    attempts.push(Attempt {
        card: card.id.clone(),
        started_ms: card.started_ms,
        ended_ms: p.now,
        from: run.from.clone(),
        since_ms: run.since_ms,
        ended_since_ms: run.ended_since_ms,
        through: run.through.clone(),
        unread: run.unread.clone(),
    });
    rearm(p, card, run, attempts);
    update_sweep_progress(p, &card.project, DISMISSED_EVENT, run.read);
    let data = json!({"project": card.project, "read": run.read, "unread": run.unread});
    p.journal(DISMISSED_EVENT, Some(card.id.as_str()), data);
}

pub(crate) fn self_finishes(card: &Card) -> bool {
    card.lookback.as_ref().is_some_and(|run| run.trigger != Trigger::Manual)
}

fn rearm(p: &mut Poster<'_>, card: &Card, run: &Run, unfinished: Vec<Attempt>) {
    let mut counts = run.at_start.unwrap_or_else(|| counts(p.state, &card.project));
    counts.memory_edits += run.own_edits;
    let (project, read, at_ms) = (card.project.clone(), run.read, p.now);
    p.other.push(Change::PutBaseline(Baseline { project, read, at_ms, counts, unfinished }));
}

fn completed(p: &mut Poster<'_>, card: &Card, run: &Run) {
    rearm(p, card, run, Vec::new());
    update_sweep_progress(p, &card.project, DONE_EVENT, run.read);
    let commit = run.through.clone().or_else(|| previous(p.state, &card.project, run.read)?.commit.clone());
    let cursor = Cursor {
        project: card.project.clone(),
        commit,
        started_ms: Some(card.started_ms),
        ended_ms: p.now,
        read: run.read,
    };
    p.journal(DONE_EVENT, Some(card.id.as_str()), json!({"cursor": cursor}));
    p.other.push(Change::PutLookback(cursor));
}

fn update_sweep_progress(p: &mut Poster<'_>, project: &ProjectId, kind: &str, read: Read) -> bool {
    let count = p.state.deep_sweep_pulses.get(project).copied().unwrap_or_default();
    let Some(count) = sweep_pulses_after(count, kind, read) else { return false };
    p.other.push(Change::SetDeepSweepPulses { project: project.clone(), count });
    true
}

/// Returns the new Pulse count when a look-back journal event advances or resets it.
pub fn sweep_pulses_after(count: u32, kind: &str, read: Read) -> Option<u32> {
    match (kind, read) {
        (DONE_EVENT, Read::Pulse) => Some(count.saturating_add(1)),
        (DONE_EVENT | DISMISSED_EVENT, Read::DeepSweep) => Some(0),
        _ => None,
    }
}

fn description(run: &Run, started_ms: i64) -> String {
    let through = run.through.as_ref().map(Sha::as_str).unwrap_or("pending clone");
    let spec = run.read.spec();
    let scope = if let Some(ended_since) = run.ended_since_ms {
        let merged = merged_scope(run, through);
        format!(
            "{merged} Read the cards that ended from {} up to {} (the start of this run).",
            stamp(ended_since),
            stamp(started_ms),
        )
    } else {
        format!("Run the `{}` read at `{through}`.", spec.name)
    };
    let mut inputs = String::new();
    if let Some(at) = &run.inputs {
        inputs = format!("\n\nRead the run's inputs in `{at}`.");
        if run.read == Read::Pulse && run.from.is_none() {
            inputs.push_str(" No recorded landing supplies the starting commit. Use the skill's cutoff fallback.");
        }
    }
    let recipe = if run.read == Read::Dream {
        "Load the `dream` skill to consolidate project memory. File no proposals.".to_owned()
    } else {
        format!(
            "Load the `looking-back` skill and follow its `{}` recipe. Leave grouped proposals and a short report.",
            spec.name
        )
    };
    let end = if run.trigger == Trigger::Manual {
        "The operator's `done` ends the run once the report is ready."
    } else {
        "The engine ends this run at `report-ready` once its questions are answered or withdrawn."
    };
    format!("{scope}{inputs}\n\nThe commit is fixed for this run. {recipe} {READY} {end} {UNREAD}")
}

const READY: &str = "End with `report-ready`, listing in `unread` what the run was given and nobody has read yet.";
const UNREAD: &str = "An empty list records it as completed. Anything listed ends it unfinished, and the next run covers the same range again.";

fn merged_scope(run: &Run, through: &str) -> String {
    match &run.from {
        Some(from) => format!("Read every change in `{from}..{through}`, carded or not."),
        None => {
            let since = run.since_ms.unwrap_or_default();
            format!(
                "Read every change that landed on the base since {} (epoch milliseconds: {since}), through `{through}`. \
                 Count when changes landed, never their commits' own dates.",
                stamp(since)
            )
        }
    }
}

fn stamp(ms: i64) -> String {
    let (y, mo, d, h, mi, s) = crate::state::names::civil_from_ms(ms);
    format!("{y:04}-{mo:02}-{d:02} {h:02}:{mi:02}:{s:02} UTC")
}

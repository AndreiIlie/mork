//! Look-back report cards have no board file; each run owns its range until its completion advances the cursor.

use mork_types::card::{Card, Mode};
use mork_types::lookback::{Baseline, Counts, Cursor, INPUT_FILE, Read, Run, Trigger};
use mork_types::reply::Role;
use mork_types::routing::{Axes, NEUTRAL_HARDNESS, hardness};
use mork_types::{CardId, ProjectId, Sha};
use serde_json::{Value, json};

use crate::decide::{Ctx, Decision};
use crate::post::Poster;
use crate::state::{Change, State};

const WEEK_MS: i64 = 7 * 86_400_000;

/// The journal kind of a completed look-back.
pub const DONE_EVENT: &str = "lookback.done";
/// The journal kind of a dismissed look-back that consumes a Deep sweep unlock.
pub const DISMISSED_EVENT: &str = "lookback.dismissed";

pub(crate) fn automatic(card: &Card) -> bool {
    card.lookback.as_ref().is_some_and(|r| r.trigger == Trigger::Auto)
}

pub(crate) fn audit(read: Read, role: Role, axes: Option<&Axes>) -> Option<f64> {
    use crate::routing::{AUDIT_BOOST, AUDIT_HARDNESS};

    match (read, role) {
        (Read::Pulse | Read::DeepSweep, Role::Foreman) => Some(AUDIT_HARDNESS),
        (Read::Pulse | Read::DeepSweep, Role::Researcher) => {
            Some((axes.map_or(NEUTRAL_HARDNESS, |axes| hardness(axes.values())) + AUDIT_BOOST).min(1.0))
        }
        _ => None,
    }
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
    let id = begin(&mut p, project, read, Start::Manual, ctx);
    let mut d = Decision::ok(json!({"lookback": {"card": id}}));
    p.finish(&mut d);
    d
}

pub(super) enum Start<'a> {
    Manual,
    Scheduled(&'a str),
    Auto(&'a super::trigger::Offer, &'a super::trigger::Progress),
}

pub(super) fn begin(p: &mut Poster<'_>, project: &ProjectId, read: Read, start: Start<'_>, ctx: Ctx<'_>) -> CardId {
    let state = p.state;
    let id = next_id(state, project.as_str());
    let trigger = match start {
        Start::Manual => Trigger::Manual,
        Start::Scheduled(_) => Trigger::Scheduled,
        Start::Auto(..) => Trigger::Auto,
    };
    let window = window(state, project, read, trigger, ctx.now);
    let title = format!("{} on {project}", read.spec().button);
    let mut c = Card::new(id.clone(), project.as_str(), &title, Mode::Report, 1, ctx.now);
    c.delegated = crate::messages::auto::on(state, project);
    c.port = super::start::port(p, ctx);
    c.description = description(&window, ctx.now, false);
    c.lookback = Some(window);
    c.first_seq = p.next_seq;
    p.put_card(c);
    p.touch_place(id.as_str());
    let mut data = json!({"run": 1, "mode": "report", "trigger": trigger});
    match start {
        Start::Manual => {}
        Start::Scheduled(met) => data["threshold"] = json!(met),
        Start::Auto(routed, progress) => {
            let pair = &routed.pair.offer;
            let who = crate::messages::requests::agent_of(&id, mork_types::reply::Role::Foreman);
            let mut agent = crate::post::new_agent(&who);
            agent.seen = p.next_seq;
            agent.seen_before = agent.seen;
            agent.choice = Some(
                pair.choice(mork_types::config::SeatPhase::Report, routed.row["why"].as_str().unwrap_or_default()),
            );
            p.put_agent(agent);
            data = json!({"run": 1, "mode": "report", "trigger": trigger,
                "spare": pair.quote.spare, "pool": pair.pool, "cli": pair.cli, "model": pair.model, "effort": pair.effort,
                "pair_score": routed.pair.score});
            progress.record(&mut data, Some(pair.quote.spare));
        }
    }
    p.journal("card.start", Some(id.as_str()), data);
    if let Start::Auto(routed, _) = start {
        p.journal("route", Some(id.as_str()), routed.row.clone());
    }
    p.fetch(project.as_str());
    id
}

fn previous<'a>(state: &'a State, project: &ProjectId, read: Read) -> Option<&'a Cursor> {
    state.lookbacks.get(project)?.get(&read)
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
        trigger,
        at_start: Some(counts(state, project)),
        own_edits: 0,
        changed: Default::default(),
    };
    if read == Read::Pulse {
        let last = previous(state, project, read);
        let week_ago = now.saturating_sub(WEEK_MS);
        run.from = last.and_then(|c| c.commit.clone());
        run.since_ms = run.from.is_none().then_some(week_ago);
        run.ended_since_ms = Some(last.and_then(|c| c.started_ms).unwrap_or(week_ago));
    }
    run
}

/// Pins the report's read to the commit selected for its clone, independently of later base refreshes.
pub fn fetched(card: &mut Card, tip: &Sha) {
    let Some(run) = card.lookback.as_mut().filter(|r| r.through.is_none()) else { return };
    run.through = Some(tip.clone());
    card.description = description(run, card.started_ms, false);
}

pub(super) fn cloned(card: &mut Card, result: &Value) {
    let (Some(run), Some(inputs)) = (card.lookback.as_mut(), result.get("lookback")) else { return };
    if let Some(from) = inputs.get("from").and_then(Value::as_str) {
        run.from = Some(Sha::new(from));
    }
    card.description = description(run, card.started_ms, true);
}

pub(super) fn dismissed(p: &mut Poster<'_>, card: &Card) {
    if let Some(run) = card.lookback.as_ref().filter(|r| r.trigger != Trigger::Manual) {
        rearm(p, card, run);
        if update_sweep_progress(p, &card.project, DISMISSED_EVENT, run.read) {
            p.journal(DISMISSED_EVENT, Some(card.id.as_str()), json!({"project": card.project, "read": run.read}));
        }
    }
}

pub(crate) fn self_finishes(card: &Card) -> bool {
    card.lookback.as_ref().is_some_and(|run| run.trigger != Trigger::Manual)
}

fn rearm(p: &mut Poster<'_>, card: &Card, run: &Run) {
    let mut counts = run.at_start.unwrap_or_else(|| counts(p.state, &card.project));
    counts.memory_edits += run.own_edits;
    p.other.push(Change::PutBaseline(Baseline { project: card.project.clone(), read: run.read, at_ms: p.now, counts }));
}

pub(super) fn completed(p: &mut Poster<'_>, card: &Card) {
    let Some(run) = card.lookback.as_ref() else { return };
    rearm(p, card, run);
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

fn description(run: &Run, started_ms: i64, prepared: bool) -> String {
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
    if prepared {
        inputs = format!("\n\nRead the run's inputs in `{INPUT_FILE}`.");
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
        "The operator's `done` records the run once the report is ready."
    } else {
        "The engine records and ends this run at `report-ready` once its questions are answered or withdrawn."
    };
    format!("{scope}{inputs}\n\nThe commit is fixed for this run. {recipe} End with `report-ready`. {end}")
}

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

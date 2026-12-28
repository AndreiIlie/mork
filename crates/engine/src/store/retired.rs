// fac-312 removed the standalone researchers: an older state's transcripts stay, its research
// records are rows no build reads, and its runtime records are skipped as it loads, never resumed.

use mork_core::state::{Change, State};
use mork_types::CardId;
use mork_types::action::{Action, ActionWhat};
use mork_types::state::Sender;
use mork_types::work::Purpose;
use rusqlite::Transaction;
use serde_json::Value;

/// The version whose upgrade deletes the retired seats below: planners and a card's numbered builder children.
pub(super) const SEATS_GONE: u32 = 70;

// INVARIANT: no role decodes `planner` and no build makes a builder with a parent, so these rows would stop a load.
// Room builders and their DMs have no parent; places, messages and events stay, so the seats' history still reads.
pub(super) fn drop_old_seats(tx: &Transaction<'_>) -> rusqlite::Result<usize> {
    tx.execute(
        "DELETE FROM entities WHERE kind = 'agent' AND (json_extract(data, '$.role') = 'planner'
             OR json_extract(data, '$.role') = 'builder' AND json_extract(data, '$.parent') IS NOT NULL)",
        [],
    )
}

/// The version whose upgrade deletes the retired baseline seats and rewrites their cards' baseline mock step (fac-916).
pub(super) const BASELINE_GONE: u32 = 71;

// INVARIANT: no role or mock step decodes `baseline`, so these rows would stop a load or every read of their card.
// A card left at its baseline step reads as its mock open at brief, where a visual brief now starts.
pub(super) fn drop_baselines(tx: &Transaction<'_>) -> rusqlite::Result<usize> {
    let seats =
        tx.execute("DELETE FROM entities WHERE kind = 'agent' AND json_extract(data, '$.role') = 'baseline'", [])?;
    let steps = tx.execute(
        "UPDATE entities SET data = json_set(data, '$.mock.step', 'open')
             WHERE kind = 'card' AND json_extract(data, '$.mock.step') = 'baseline'",
        [],
    )?;
    Ok(seats + steps)
}

/// The version whose upgrade deletes plat's work, asks and stream lines (fac-960).
pub(super) const PLAT_GONE: u32 = 73;

const PLAT_WORK: &str = "('plat-check', 'plat-approve', 'plat-verify', 'plat-amend', 'plat-apply')";

// INVARIANT: no purpose or ask kind decodes plat's, so these rows would stop a load, an ended card's reads or an
// orchestrator's stream. A landed card's owed plat apply becomes its bundle first.
pub(super) fn drop_plat(tx: &Transaction<'_>) -> super::Result<usize> {
    let mut changed = move_on(tx)?;
    let deletes = [
        // A plat job's start and run rows name only the job: they keep its card's journal once its row goes.
        format!(
            "UPDATE events SET card = (SELECT json_extract(j.data, '$.purpose.card') FROM jobs AS j
                 WHERE j.id = json_extract(events.data, '$.job'))
             WHERE card IS NULL AND kind IN ('job.intent', 'job.running') AND json_extract(data, '$.job') IN
                 (SELECT id FROM jobs WHERE json_extract(data, '$.purpose.purpose') IN {PLAT_WORK})"
        ),
        format!("DELETE FROM entities WHERE kind = 'owed-work' AND json_extract(data, '$.purpose') IN {PLAT_WORK}"),
        format!("DELETE FROM jobs WHERE json_extract(data, '$.purpose.purpose') IN {PLAT_WORK}"),
        "DELETE FROM entities WHERE kind = 'ask' AND json_extract(data, '$.kind') = 'plat-mismatch'".to_owned(),
        "DELETE FROM pa_events WHERE json_extract(data, '$.kind') = 'plat-mismatch'
             OR json_extract(data, '$.ask.kind') = 'plat-mismatch'"
            .to_owned(),
        format!(
            "UPDATE entities SET data = json_set(data, '$.failed_job', NULL)
             WHERE kind = 'card' AND json_extract(data, '$.failed_job.purpose') IN {PLAT_WORK}"
        ),
    ];
    for sql in deletes {
        changed += tx.execute(&sql, [])?;
    }
    Ok(changed)
}

// A landed card whose plat apply was still owed owes the bundle that removes its clone instead. Only a drained state
// reaches this step, so no live card waits on plat and no plat job runs.
fn move_on(tx: &Transaction<'_>) -> super::Result<usize> {
    let sql = "SELECT json_extract(data, '$.card') FROM entities AS w
               WHERE kind = 'owed-work' AND json_extract(data, '$.purpose') = 'plat-apply' AND EXISTS
                   (SELECT 1 FROM entities AS c WHERE c.kind = 'card' AND c.id = json_extract(w.data, '$.card')
                        AND json_extract(c.data, '$.stage') = 'done')";
    let mut stmt = tx.prepare(sql)?;
    let cards = stmt.query_map([], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
    for id in &cards {
        let w = Purpose::Bundle {
            card: CardId::new(id),
            base_in: None,
            recover: None,
            refresh: None,
            writer: None,
            pushed: false,
        };
        super::write_change(tx, &Change::PutOwedWork(w))?;
    }
    Ok(cards.len())
}

/// The version whose upgrade deletes the wall-test runs outside every wall (fac-1015).
pub(super) const WALL_TESTS_GONE: u32 = 82;

// INVARIANT: no purpose or lease kind decodes a wall-test run's, so these rows would stop a load or an ended card's
// reads. Its start and run events name only the job: they keep its card's journal once its row goes.
pub(super) fn drop_wall_tests(tx: &Transaction<'_>) -> super::Result<usize> {
    let mut changed = owe_whole_suites(tx)?;
    for sql in [
        "UPDATE events SET card = (SELECT json_extract(j.data, '$.purpose.card') FROM jobs AS j
             WHERE j.id = json_extract(events.data, '$.job'))
         WHERE card IS NULL AND kind IN ('job.intent', 'job.running') AND json_extract(data, '$.job') IN
             (SELECT id FROM jobs WHERE json_extract(data, '$.purpose.purpose') = 'wall-tests')",
        "DELETE FROM jobs WHERE json_extract(data, '$.purpose.purpose') = 'wall-tests'",
        "DELETE FROM entities WHERE kind = 'owed-work' AND json_extract(data, '$.purpose') = 'wall-tests'",
        "DELETE FROM entities WHERE kind = 'lease' AND json_extract(data, '$.kind') = 'walls'",
    ] {
        changed += tx.execute(sql, [])?;
    }
    Ok(changed)
}

// Owed work is stored under its own JSON: a run owed as `unwalled` would keep a key no build makes, so it would never
// be removed and would run again at every start. It is owed as the whole suite's run instead.
fn owe_whole_suites(tx: &Transaction<'_>) -> super::Result<usize> {
    let sql = "SELECT id, data FROM entities WHERE kind = 'owed-work'
               AND json_extract(data, '$.purpose') = 'train-run' AND json_extract(data, '$.unwalled')";
    let mut stmt = tx.prepare(sql)?;
    let owed =
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<Vec<(String, String)>>>()?;
    for (id, data) in &owed {
        super::drop_entity(tx, "owed-work", id)?;
        super::write_change(tx, &Change::PutOwedWork(serde_json::from_str(data)?))?;
    }
    Ok(owed.len())
}

const PURPOSES: [&str; 2] = ["research", "research-install"];

// Its purposes are no variant this build decodes: their records would stop the state loading.
pub(super) fn research_purpose(purpose: &Value) -> bool {
    purpose.get("purpose").and_then(Value::as_str).is_some_and(|p| PURPOSES.contains(&p))
}

// Retired steps' asks are of no kind this build decodes; startup recovery resumes their cards
// without those steps (fac-329, fac-411).
pub(super) fn step_ask(ask: &Value) -> bool {
    matches!(ask.get("kind").and_then(Value::as_str), Some("architecture" | "preview"))
}

// fac-591 retired the mocker seat: its role is no variant this build decodes, and the start hands its mock to the
// planner.
pub(super) fn mocker(agent: &Value) -> bool {
    agent.get("role").and_then(Value::as_str) == Some("mocker")
}

// A research's place is `r-<n>`, of no card; its agents' keys and its jobs' owners begin with it.
fn research_place(s: &State, key: &str) -> bool {
    let place = key.split('/').next().unwrap_or_default();
    let n = place.strip_prefix("r-").unwrap_or_default();
    let card = mork_types::CardId::new(place);
    !n.is_empty()
        && n.bytes().all(|b| b.is_ascii_digit())
        && !s.cards.contains_key(&card)
        && !s.unloaded.cards.contains_key(&card)
}

// Nothing of a research may wake, hold a slot or wait on an answer: no researcher would take it.
pub(super) fn drop_research(s: &mut State) {
    let mut agents = std::mem::take(&mut s.agents);
    agents.retain(|k, _| !research_place(s, k.as_str()));
    s.agents = agents;
    let mut asks = std::mem::take(&mut s.asks);
    asks.retain(|_, a| !research_place(s, a.place.as_str()));
    s.asks = asks;
    let mut leases = std::mem::take(&mut s.leases);
    leases.retain(|_, l| !research_place(s, l.holder.as_str()));
    s.leases = leases;
    let mut jobs = std::mem::take(&mut s.jobs);
    jobs.retain(|_, j| !research_place(s, j.owner.as_str()));
    s.jobs = jobs;
    let mut actions = std::mem::take(&mut s.actions);
    actions.retain(|_, a| !research_door(s, a));
    s.actions = actions;
}

// A door call of a research would run on startup and drop its news: its requester is gone.
fn research_door(s: &State, a: &Action) -> bool {
    let ActionWhat::Door(call) = &a.what else { return false };
    research_place(s, call.place.as_str()) || matches!(&call.from, Sender::Agent(k) if research_place(s, k.as_str()))
}

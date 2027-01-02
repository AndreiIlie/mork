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

/// The version whose upgrade deletes the retired baseline seats (fac-916).
pub(super) const BASELINE_GONE: u32 = 71;

// INVARIANT: no role decodes `baseline`, so these rows would stop a load.
pub(super) fn drop_baselines(tx: &Transaction<'_>) -> rusqlite::Result<usize> {
    tx.execute("DELETE FROM entities WHERE kind = 'agent' AND json_extract(data, '$.role') = 'baseline'", [])
}

/// The version whose upgrade deletes plat's work, asks and stream lines (fac-960).
pub(super) const PLAT_GONE: u32 = 73;

// A work job's start and run events name only the job: they keep its card's journal once its row goes.
fn keep_job_lines(purposes: &str) -> String {
    format!(
        "UPDATE events SET card = (SELECT json_extract(j.data, '$.purpose.card') FROM jobs AS j
             WHERE j.id = json_extract(events.data, '$.job'))
         WHERE card IS NULL AND kind IN ('job.intent', 'job.running') AND json_extract(data, '$.job') IN
             (SELECT id FROM jobs WHERE json_extract(data, '$.purpose.purpose') IN {purposes})"
    )
}

const PLAT_WORK: &str = "('plat-check', 'plat-approve', 'plat-verify', 'plat-amend', 'plat-apply')";

// INVARIANT: no purpose or ask kind decodes plat's, so these rows would stop a load, an ended card's reads or an
// orchestrator's stream. A landed card's owed plat apply becomes its bundle first.
pub(super) fn drop_plat(tx: &Transaction<'_>) -> super::Result<usize> {
    let mut changed = move_on(tx)?;
    let deletes = [
        keep_job_lines(PLAT_WORK),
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
// reads.
pub(super) fn drop_wall_tests(tx: &Transaction<'_>) -> super::Result<usize> {
    let mut changed = 0;
    for sql in [
        keep_job_lines("('wall-tests')").as_str(),
        "DELETE FROM jobs WHERE json_extract(data, '$.purpose.purpose') = 'wall-tests'",
        "DELETE FROM entities WHERE kind = 'owed-work' AND json_extract(data, '$.purpose') = 'wall-tests'",
        "DELETE FROM entities WHERE kind = 'lease' AND json_extract(data, '$.kind') = 'walls'",
    ] {
        changed += tx.execute(sql, [])?;
    }
    Ok(changed)
}

const HOST_WORK: &str = "('sandbox', 'snapshot', 'suite', 'join-test', 'incorporate', 'final')";
const HOST_REMOVALS: &str = "('remove-train', 'remove-sandbox')";

// INVARIANT: no purpose, action or lease of this build decodes these rows, so they would stop a load or an ended card's
// reads. Only a drained state reaches this step: no job, seat or sandbox of the host's is live.
pub(super) fn drop_host_work(tx: &Transaction<'_>) -> super::Result<usize> {
    let mut changed = 0;
    for sql in [
        keep_job_lines(HOST_WORK),
        format!("DELETE FROM jobs WHERE json_extract(data, '$.purpose.purpose') IN {HOST_WORK}"),
        format!("DELETE FROM entities WHERE kind = 'owed-work' AND json_extract(data, '$.purpose') IN {HOST_WORK}"),
        format!(
            "UPDATE entities SET data = json_set(data, '$.failed_job', NULL)
             WHERE kind = 'card' AND json_extract(data, '$.failed_job.purpose') IN {HOST_WORK}"
        ),
        format!(
            "UPDATE entities SET data = json_set(data, '$.gates.slot_wait', NULL)
             WHERE kind = 'card' AND json_extract(data, '$.gates.slot_wait.purpose') IN {HOST_WORK}"
        ),
        // Nothing would free an agent's lease, and its slot with it, any more.
        "DELETE FROM entities WHERE kind = 'lease' AND json_extract(data, '$.holder') <> 'engine'".to_owned(),
        // An ask over one of the actions deleted next could be answered no more.
        format!(
            "UPDATE entities SET data = json_set(data, '$.open', json('false'))
             WHERE kind = 'ask' AND json_extract(data, '$.open') AND json_extract(data, '$.action') IN
                 (SELECT id FROM actions WHERE json_extract(data, '$.what.kind') IN {HOST_REMOVALS})"
        ),
        format!("DELETE FROM actions WHERE json_extract(data, '$.what.kind') IN {HOST_REMOVALS}"),
    ] {
        changed += tx.execute(&sql, [])?;
    }
    // Retired check and retry rows stay until verification::migrate runs; it rewrites owed keys afterwards.
    Ok(changed)
}

// Owed work is stored under its own JSON: a field that is gone would leave a key no build makes, so the work would never
// be removed and would run again at every start.
pub(super) fn owe_under_new_keys(tx: &Transaction<'_>) -> super::Result<usize> {
    let mut stmt = tx.prepare("SELECT id, data FROM entities WHERE kind = 'owed-work'")?;
    let owed =
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<Vec<(String, String)>>>()?;
    let mut changed = 0;
    for (id, data) in &owed {
        let v: Value = serde_json::from_str(data)?;
        if research_purpose(&v) {
            continue;
        }
        let w: Purpose = serde_json::from_value(v)?;
        if w.key() != *id {
            super::drop_entity(tx, "owed-work", id)?;
            super::write_change(tx, &Change::PutOwedWork(w))?;
            changed += 1;
        }
    }
    Ok(changed)
}

/// The version whose upgrade deletes what the retired Dream look-back left.
pub(super) const DREAM_GONE: u32 = 97;

// INVARIANT: no read decodes `dream`, so these rows would stop a load or an ended card's reads. A finished card stays a
// report card, its room, report and journal untouched.
pub(super) fn drop_dreams(tx: &Transaction<'_>) -> rusqlite::Result<usize> {
    let cards = tx.execute(
        "UPDATE entities SET data = json_remove(data, '$.lookback')
         WHERE kind = 'card' AND json_extract(data, '$.lookback.read') = 'dream'",
        [],
    )?;
    let counted = tx.execute(
        "DELETE FROM entities WHERE kind IN ('lookback', 'pass-baseline') AND json_extract(data, '$.read') = 'dream'",
        [],
    )?;
    Ok(cards + counted)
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

// fac-591 retired the mocker seat: its role is no variant this build decodes, so its row is skipped as the state
// loads.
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

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use mork_core::state::{Change, State};
    use mork_types::CardId;
    use mork_types::card::{Card, Mode, Stage};
    use mork_types::lookback::{Baseline, Cursor, Read, Run};
    use mork_types::state::{Message, Place};
    use rusqlite::Connection;
    use serde_json::json;

    use super::super::{Store, schema, upgrade};

    const SQL_DREAM: &str = "UPDATE entities SET
         id = replace(id, 'app/pulse', 'app/dream'),
         data = CASE kind WHEN 'card' THEN json_set(data, '$.lookback.read', 'dream', '$.lookback.own_edits', 2)
                     ELSE json_set(data, '$.read', 'dream') END
         WHERE id IN ('lookback-app-1', 'app/pulse') AND kind IN ('card', 'lookback', 'pass-baseline')";

    fn looked_back(id: &str, read: Read) -> Change {
        let mut card = Card::new(id.into(), "app", "Look back", Mode::Report, 1, 1);
        card.stage = Stage::Done;
        card.description = "What it read.".into();
        let run = json!({"read": read, "from": null, "since_ms": 1, "ended_since_ms": null, "through": "base"});
        card.lookback = Some(serde_json::from_value::<Run>(run).unwrap());
        Change::PutCard(Box::new(card))
    }

    fn passed(read: Read) -> [Change; 2] {
        let cursor = Cursor { project: "app".into(), commit: None, started_ms: Some(1), ended_ms: 2, read };
        let baseline = json!({"project": "app", "read": read, "at_ms": 2,
                              "counts": {"landings": 0, "memory_edits": 0, "note": 0}});
        [Change::PutLookback(cursor), Change::PutBaseline(serde_json::from_value::<Baseline>(baseline).unwrap())]
    }

    fn message() -> Message {
        serde_json::from_value(json!({
            "seq": 1, "place": "lookback-app-1", "time": 1, "from": "engine", "to": null, "kind": "engine",
            "headline": "", "text": "The report.", "number": null, "hand": null, "images": [], "findings": []
        }))
        .unwrap()
    }

    // Rows are written by this build's own writer as Pulse's, then given the retired read.
    fn version_96() -> Store {
        let conn = Connection::open_in_memory().unwrap();
        let tx = conn.unchecked_transaction().unwrap();
        schema::create(&tx).unwrap();
        tx.commit().unwrap();
        let mut store = Store { conn, path: ":memory:".into(), version: 96 };
        let mut changes = vec![
            looked_back("lookback-app-1", Read::Pulse),
            looked_back("lookback-app-2", Read::DeepSweep),
            Change::PutPlace(Place { id: "lookback-app-1".into(), next_number: 2 }),
            Change::AddMessage(message()),
        ];
        changes.extend(passed(Read::Pulse));
        changes.extend(passed(Read::DeepSweep));
        store.commit(&changes, &[], 1).unwrap();
        assert_eq!(store.conn.execute(SQL_DREAM, []).unwrap(), 3);
        store
    }

    #[test]
    fn a_finished_dream_card_reads_after_the_upgrade() {
        let store = version_96();
        assert!(store.load().is_err());

        let tx = store.conn.unchecked_transaction().unwrap();
        upgrade::run(&tx, 96, "test").unwrap();
        tx.commit().unwrap();

        let mut state: State = store.load().unwrap();
        assert_eq!(state.lookbacks["app"].keys().collect::<Vec<_>>(), [&Read::DeepSweep]);
        assert_eq!(state.baselines.keys().map(|(_, read)| *read).collect::<Vec<_>>(), [Read::DeepSweep]);
        let ids = BTreeSet::from([CardId::new("lookback-app-1"), CardId::new("lookback-app-2")]);
        for (id, records) in store.cards_records(&ids).unwrap() {
            state.absorb(&id, records);
        }
        let dream = &state.cards["lookback-app-1"];
        assert_eq!((dream.stage, dream.description.as_str()), (Stage::Done, "What it read."));
        assert!(dream.lookback.is_none());
        assert_eq!(state.messages_in("lookback-app-1").map(|m| m.text.as_str()).collect::<Vec<_>>(), ["The report."]);
        assert_eq!(state.cards["lookback-app-2"].lookback.as_ref().unwrap().read, Read::DeepSweep);
    }
}

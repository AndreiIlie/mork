// fac-312 removed the standalone researchers: an older state's transcripts stay, its research
// records are rows no build reads, and its runtime records are skipped as it loads, never resumed.

use mork_core::state::State;
use mork_types::action::{Action, ActionWhat};
use mork_types::state::Sender;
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

#[cfg(test)]
mod tests {
    use mork_core::messages::places::Who;
    use mork_core::state::Change;
    use mork_types::card::{Card, Mode, Stage};
    use mork_types::reply::Role;

    use super::super::Store;

    fn card(id: &str, stage: Stage) -> Change {
        let mut c = Card::new(id.into(), "web", "A card", Mode::Full, 1, 10);
        c.stage = stage;
        Change::PutCard(Box::new(c))
    }

    // An agent row as a version 69 state kept it: a role this build may no longer decode, and an optional parent.
    fn row(key: &str, role: &str, parent: Option<&str>) -> String {
        let place = key.split('/').next().unwrap_or_default();
        let who = Who { key: key.into(), seat: role.into(), role: Role::Builder, place: place.into() };
        let mut v = serde_json::to_value(mork_core::post::new_agent(&who)).unwrap();
        v["role"] = serde_json::json!(role);
        v["parent"] = serde_json::json!(parent);
        v.to_string()
    }

    #[test]
    // why: a failed database operation fails this test.
    #[allow(clippy::unwrap_used)]
    fn a_version_69_state_opens_at_70_without_its_planners_and_builder_children() {
        let dir = std::env::temp_dir().join(format!("mork-state-v69-{}", crate::random::uuid().unwrap()));
        std::fs::create_dir(&dir).unwrap();
        let db = dir.join("state.db");
        let mut store = Store::open(&db, "test").unwrap();
        store.commit(&[card("web-1", Stage::Done), card("web-2", Stage::Build)], &[], 1).unwrap();
        let rows = [
            ("web-1/foreman", row("web-1/foreman", "foreman", None)),
            ("web-1/planner", row("web-1/planner", "planner", None)),
            ("web-1/builder-1", row("web-1/builder-1", "builder", Some("web-1/foreman"))),
            ("web-2/builder", row("web-2/builder", "builder", None)),
            ("web-2/builder/dm", row("web-2/builder/dm", "builder", None)),
            ("web-2/builder-1", row("web-2/builder-1", "builder", Some("web-2/builder"))),
        ];
        for (id, data) in rows {
            store.conn.execute("INSERT INTO entities (kind, id, data) VALUES ('agent', ?1, ?2)", [id, &data]).unwrap();
        }
        store.conn.pragma_update(None, "user_version", 69).unwrap();
        drop(store);
        let store = Store::open(&db, "test").unwrap();
        assert_eq!(store.version, crate::store::schema::NEWEST);
        let mut kept = store.conn.prepare("SELECT id FROM entities WHERE kind = 'agent' ORDER BY id").unwrap();
        let kept: Vec<String> = kept.query_map([], |r| r.get(0)).unwrap().collect::<Result<_, _>>().unwrap();
        assert_eq!(kept, ["web-1/foreman", "web-2/builder", "web-2/builder/dm"]);
        let state = store.load().unwrap();
        assert!(state.unloaded.cards.contains_key("web-1"));
        let live: Vec<&str> = state.agents.keys().map(|k| k.as_str()).collect();
        assert_eq!(live, ["web-2/builder", "web-2/builder/dm"]);
        // The done card's records, as a view of it reads them, keep only its room seat.
        let (_, records) = store.cards_records(&[mork_types::CardId::new("web-1")].into()).unwrap().remove(0);
        assert_eq!(records.card.unwrap().stage, Stage::Done);
        assert_eq!(records.agents.iter().map(|a| a.key.as_str()).collect::<Vec<_>>(), ["web-1/foreman"]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    // why: a failed database operation fails this test.
    #[allow(clippy::unwrap_used)]
    fn a_version_70_state_opens_at_latest_without_its_baseline_seats_or_steps() {
        let dir = std::env::temp_dir().join(format!("mork-state-v70-{}", crate::random::uuid().unwrap()));
        std::fs::create_dir(&dir).unwrap();
        let db = dir.join("state.db");
        let mut store = Store::open(&db, "test").unwrap();
        store.commit(&[card("web-1", Stage::Closed), card("web-2", Stage::Brief)], &[], 1).unwrap();
        for id in ["web-1", "web-2"] {
            let sql =
                "UPDATE entities SET data = json_set(data, '$.mock', json('{\"step\":\"baseline\",\"port\":41001}'))
                 WHERE kind = 'card' AND id = ?1";
            store.conn.execute(sql, [id]).unwrap();
        }
        let rows = [
            ("web-2/builder", row("web-2/builder", "builder", None)),
            ("web-2/baseline-1", row("web-2/baseline-1", "baseline", Some("web-2/builder"))),
        ];
        for (id, data) in rows {
            store.conn.execute("INSERT INTO entities (kind, id, data) VALUES ('agent', ?1, ?2)", [id, &data]).unwrap();
        }
        store.conn.pragma_update(None, "user_version", 70).unwrap();
        drop(store);
        let store = Store::open(&db, "test").unwrap();
        assert_eq!(store.version, crate::store::schema::NEWEST);
        let state = store.load().unwrap();
        let live: Vec<&str> = state.agents.keys().map(|k| k.as_str()).collect();
        assert_eq!(live, ["web-2/builder"]);
        let mock = state.cards["web-2"].mock.unwrap();
        assert_eq!((mock.step, mock.port), (mork_types::card::MockStep::Open, Some(41001)));
        // The closed card's records, as a view or a history search reads them, decode again.
        let (_, records) = store.cards_records(&[mork_types::CardId::new("web-1")].into()).unwrap().remove(0);
        assert_eq!(records.card.unwrap().mock.unwrap().step, mork_types::card::MockStep::Open);
        std::fs::remove_dir_all(dir).unwrap();
    }
}

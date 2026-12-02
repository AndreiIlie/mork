// fac-312 removed the standalone researchers: an older state's transcripts stay, its research
// records are rows no build reads, and its runtime records are skipped as it loads, never resumed.

use mork_core::state::State;
use mork_types::action::{Action, ActionWhat};
use mork_types::card::{Card, Stage};
use mork_types::state::Sender;
use rusqlite::{Transaction, params};
use serde_json::Value;

// A new run must not make archived seats eligible for live loading; its own room builder, written first, stays.
pub(super) fn drop_archived_seats(tx: &Transaction<'_>, card: &Card) -> super::Result<()> {
    if card.stage == Stage::Starting && card.run > 1 {
        tx.execute(
            "DELETE FROM entities
             WHERE kind = 'agent' AND id > ?1 || '/' AND id < ?1 || '0'
             AND (json_extract(data, '$.role') = 'planner'
                 OR json_extract(data, '$.role') = 'builder' AND json_extract(data, '$.parent') IS NOT NULL)
             AND EXISTS (SELECT 1 FROM entities AS prior WHERE prior.kind = 'card' AND prior.id = ?1
                 AND json_extract(prior.data, '$.stage') IN ('done', 'closed')
                 AND json_extract(prior.data, '$.run') < ?2)",
            params![card.id.as_str(), card.run],
        )?;
    }
    Ok(())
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

/// Archive seats keep their message places even when their old seat records are retired: a card's builder children
/// went with the room builder that replaced them.
pub(super) fn old_seat(s: &State, agent: &Value) -> bool {
    match agent.get("role").and_then(Value::as_str) {
        Some("builder") => agent.get("parent").is_some_and(|p| !p.is_null()),
        Some("planner") => agent
            .get("key")
            .and_then(Value::as_str)
            .and_then(|k| k.split_once('/'))
            .and_then(|(card, _)| s.cards.get(card))
            .is_some_and(|c| !c.stage.is_live()),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use mork_core::messages::places::Who;
    use mork_core::state::Change;
    use mork_types::card::{Card, Mode, Stage};
    use mork_types::reply::Role;

    use super::super::Store;

    fn seat(key: &str, parent: Option<&str>) -> Change {
        let who = Who { key: key.into(), seat: "builder".into(), role: Role::Builder, place: "web-1".into() };
        let mut a = mork_core::post::new_agent(&who);
        a.parent = parent.map(Into::into);
        Change::PutAgent(a)
    }

    fn card(run: u32, stage: Stage) -> Change {
        let mut c = Card::new("web-1".into(), "web", "A card", Mode::Full, run, 10);
        c.stage = stage;
        Change::PutCard(Box::new(c))
    }

    #[test]
    // why: a failed database operation fails this test.
    #[allow(clippy::unwrap_used)]
    fn a_new_run_keeps_its_room_builder_and_retires_the_last_runs_builder_children() {
        let dir = std::env::temp_dir().join(format!("mork-state-seats-{}", crate::random::uuid().unwrap()));
        std::fs::create_dir(&dir).unwrap();
        let db = dir.join("state.db");
        let mut store = Store::open(&db, "test").unwrap();
        let old = [card(1, Stage::Done), seat("web-1/builder", None), seat("web-1/builder-1", Some("web-1/foreman"))];
        store.commit(&old, &[], 1).unwrap();
        // The new run's start writes its room builder before its card, as a decision's changes come.
        store.commit(&[seat("web-1/builder", None), card(2, Stage::Starting)], &[], 2).unwrap();
        let rows: i64 =
            store.conn.query_row("SELECT count(*) FROM entities WHERE kind = 'agent'", [], |r| r.get(0)).unwrap();
        assert_eq!(rows, 1, "only the new run's room builder stays stored");
        drop(store);
        let state = Store::open(&db, "test").unwrap().load().unwrap();
        assert_eq!(state.agents.keys().map(|k| k.as_str()).collect::<Vec<_>>(), ["web-1/builder"]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    // why: a failed database operation fails this test.
    #[allow(clippy::unwrap_used)]
    fn a_live_cards_builder_child_is_skipped_as_it_loads_and_its_room_builder_kept() {
        let dir = std::env::temp_dir().join(format!("mork-state-children-{}", crate::random::uuid().unwrap()));
        std::fs::create_dir(&dir).unwrap();
        let db = dir.join("state.db");
        let mut store = Store::open(&db, "test").unwrap();
        let live = [card(1, Stage::Build), seat("web-1/builder", None), seat("web-1/builder-1", Some("web-1/foreman"))];
        store.commit(&live, &[], 1).unwrap();
        drop(store);
        let state = Store::open(&db, "test").unwrap().load().unwrap();
        assert_eq!(state.agents.keys().map(|k| k.as_str()).collect::<Vec<_>>(), ["web-1/builder"]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    // An agent row as a version 64 state kept it, with the fields this build no longer reads.
    fn old_row(key: &str, role: Role, parent: Option<&str>) -> String {
        let who = Who { key: key.into(), seat: role.as_str().into(), role, place: "web-1".into() };
        let mut v = serde_json::to_value(mork_core::post::new_agent(&who)).unwrap();
        v["parent"] = serde_json::json!(parent);
        if parent.is_some() {
            v["deliverable"] = serde_json::json!("Implementation");
            v["builder_news"] = serde_json::json!([]);
        }
        v.to_string()
    }

    #[test]
    // why: a failed database operation fails this test.
    #[allow(clippy::unwrap_used)]
    fn a_drained_version_64_state_opens_at_newest_with_its_done_cards_old_seats() {
        let dir = std::env::temp_dir().join(format!("mork-state-v64-{}", crate::random::uuid().unwrap()));
        std::fs::create_dir(&dir).unwrap();
        let db = dir.join("state.db");
        let mut store = Store::open(&db, "test").unwrap();
        store.commit(&[card(1, Stage::Done)], &[], 1).unwrap();
        let rows = [
            ("web-1/foreman", old_row("web-1/foreman", Role::Foreman, None)),
            ("web-1/builder-1", old_row("web-1/builder-1", Role::Builder, Some("web-1/foreman"))),
        ];
        for (id, data) in rows {
            store.conn.execute("INSERT INTO entities (kind, id, data) VALUES ('agent', ?1, ?2)", [id, &data]).unwrap();
        }
        store.conn.pragma_update(None, "user_version", 64).unwrap();
        drop(store);
        let store = Store::open(&db, "test").unwrap();
        assert_eq!(store.version, super::super::schema::NEWEST);
        assert!(store.version > 64);
        let state = store.load().unwrap();
        assert!(state.unloaded.cards.contains_key("web-1") && state.agents.is_empty());
        // The done card's records, as a view of it reads them, keep its room seat and leave the retired child out.
        let (_, records) = store.cards_records(&[mork_types::CardId::new("web-1")].into()).unwrap().remove(0);
        assert_eq!(records.card.unwrap().stage, Stage::Done);
        assert_eq!(records.agents.iter().map(|a| a.key.as_str()).collect::<Vec<_>>(), ["web-1/foreman"]);
        std::fs::remove_dir_all(dir).unwrap();
    }
}

// fac-312 removed the standalone researchers: an older state's transcripts stay, its research
// records are rows no build reads, and its runtime records are skipped as it loads, never resumed.

use mork_core::state::State;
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

/// The version whose upgrade deletes plat's work, asks and stream lines, moving on the cards waiting on them (fac-960).
pub(super) const PLAT_GONE: u32 = 73;

const PLAT_WORK: &str = "('plat-check', 'plat-approve', 'plat-verify', 'plat-amend', 'plat-apply')";

// INVARIANT: no purpose or ask kind decodes plat's, so these rows would stop a load, an ended card's reads or an
// orchestrator's stream. The cards caught waiting on plat get their head's bundle first, as if plat never ran.
pub(super) fn drop_plat(tx: &Transaction<'_>) -> super::Result<usize> {
    let mut changed = move_on(tx)?;
    let deletes = [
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

// One plat job owed or unsettled: its purpose, its card, the head its ends close on, and its id once recorded.
struct PlatWork {
    purpose: String,
    card: String,
    last: Option<String>,
    job: Option<String>,
}

fn plat_work(tx: &Transaction<'_>) -> super::Result<Vec<PlatWork>> {
    let owed = format!(
        "SELECT NULL, data FROM entities WHERE kind = 'owed-work' AND json_extract(data, '$.purpose') IN {PLAT_WORK}"
    );
    let unsettled = format!(
        "SELECT id, json_extract(data, '$.purpose') FROM jobs
         WHERE status <> 'settled' AND json_extract(data, '$.purpose.purpose') IN {PLAT_WORK}"
    );
    let mut out = Vec::new();
    for sql in [owed, unsettled] {
        let mut stmt = tx.prepare(&sql)?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, Option<String>>(0)?, r.get::<_, String>(1)?)))?;
        for row in rows {
            let (job, data) = row?;
            let v: Value = serde_json::from_str(&data)?;
            let text = |key: &str| v.get(key).and_then(Value::as_str).unwrap_or_default().to_owned();
            let last = v.get("ends").and_then(Value::as_array).and_then(|e| e.last()?.as_str().map(str::to_owned));
            out.push(PlatWork { purpose: text("purpose"), card: text("card"), last, job });
        }
    }
    Ok(out)
}

// A live card whose head holds a mismatch, or whose current verify of its head runs, gets its head's bundle answering a
// `built`; a landed card owed plat apply gets the bundle its landing owes, which removes its clone.
fn move_on(tx: &Transaction<'_>) -> super::Result<usize> {
    let work = plat_work(tx)?;
    let applying: Vec<&str> = work.iter().filter(|w| w.purpose == "plat-apply").map(|w| w.card.as_str()).collect();
    let mut stmt = tx.prepare(
        "SELECT id, data FROM entities WHERE kind = 'card' AND (json_extract(data, '$.gates.plat_mismatch') IS NOT NULL
             OR json_extract(data, '$.gates.plat_verifying') IS NOT NULL OR id IN (SELECT value FROM json_each(?1)))",
    )?;
    let rows =
        stmt.query_map([serde_json::to_string(&applying)?], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
    let mut caught = Vec::new();
    for row in rows {
        let (id, data) = row?;
        let c: Value = serde_json::from_str(&data)?;
        let mine: Vec<&PlatWork> = work.iter().filter(|w| w.card == id).collect();
        if let Some(built) = waiting(&c, &mine) {
            caught.push((id, built));
        }
    }
    let mut changed = 0;
    for (id, built) in caught {
        if built {
            changed += tx.execute(
                "UPDATE entities SET data = json_set(data, '$.gates.built_pending', json('true'))
                 WHERE kind = 'card' AND id = ?1",
                [&id],
            )?;
        }
        let w = Purpose::Bundle { card: CardId::new(id), base_in: None, recover: None, refresh: None, writer: None };
        super::put_entity(tx, "owed-work", &w.key(), &serde_json::to_string(&w)?)?;
        changed += 1;
    }
    Ok(changed)
}

// Whether the card waits on plat: a live one on its head's held mismatch or current verify, answered as a `built`; a
// landed one on plat apply, not.
fn waiting(c: &Value, work: &[&PlatWork]) -> Option<bool> {
    let stage = c.get("stage").and_then(Value::as_str);
    if stage == Some("done") && work.iter().any(|w| w.purpose == "plat-apply") {
        return Some(false);
    }
    let head = c.get("head").and_then(Value::as_str).filter(|_| !matches!(stage, Some("done" | "closed")))?;
    let gate = |key: &str| c.get("gates").and_then(|g| g.get(key));
    let held = gate("plat_mismatch").and_then(|m| m.get("head")).and_then(Value::as_str) == Some(head);
    let retired = |job: &str| c.get("retired").and_then(Value::as_array).is_some_and(|r| r.iter().any(|x| x == job));
    let current = |w: &&PlatWork| {
        w.purpose == "plat-verify" && w.last.as_deref() == Some(head) && !w.job.as_deref().is_some_and(retired)
    };
    let verifying = gate("plat_verifying").and_then(Value::as_str) == Some(head) && work.iter().any(current);
    (held || verifying).then_some(true)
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

    // A plat row as a version 72 state kept it, of a purpose this build no longer decodes.
    fn plat_job(id: &str, status: &str, purpose: &serde_json::Value) -> [String; 3] {
        let owner = purpose["card"].as_str().unwrap().to_owned() + "/" + purpose["purpose"].as_str().unwrap();
        let spec = serde_json::json!({"format": 1, "id": id, "kind": "check", "owner": owner, "argv": [], "cwd": "/",
                                      "mounts": [], "env": {}, "ports": null, "wall": "full", "mork_bin": "mork",
                                      "bwrap": "bwrap", "created_ms": 2});
        let settled = (status == "settled").then(|| serde_json::json!({"outcome": "applied"}));
        let job = serde_json::json!({"id": id, "kind": "check", "owner": owner, "spec": spec, "stdin": "",
                                     "io_files": {}, "status": status, "settled": settled, "settled_ms": null,
                                     "stop_requested": false, "io_copies": {}, "limits_at": 0, "purpose": purpose});
        [id.to_owned(), status.to_owned(), job.to_string()]
    }

    fn plat_ask(id: &str, open: bool) -> String {
        let card = id.split('/').next().map(mork_types::CardId::new);
        let (kind, color) = (mork_types::ask::AskKind::Answer, mork_types::ask::Color::Yellow);
        let mut v =
            serde_json::to_value(mork_types::ask::Ask::new(id.into(), "web-2", card, kind, color, "x")).unwrap();
        (v["kind"], v["open"]) = (serde_json::json!("plat-mismatch"), serde_json::json!(open));
        v.to_string()
    }

    #[test]
    // why: a failed database operation fails this test.
    #[allow(clippy::unwrap_used)]
    fn a_version_72_state_opens_at_73_without_plat_and_its_waiting_cards_move_on() {
        use mork_types::orchestrator::{OrchestratorEvent, OrchestratorWhat};
        use mork_types::work::Purpose;
        use serde_json::json;
        let dir = std::env::temp_dir().join(format!("mork-state-v72-{}", crate::random::uuid().unwrap()));
        std::fs::create_dir(&dir).unwrap();
        let db = dir.join("state.db");
        let mut store = Store::open(&db, "test").unwrap();
        let head = |n: &str| n.repeat(40);
        let (verify1, verify3) = ("20261207-120000-web-1-plat-verify-0a1b", "20261207-120000-web-3-plat-verify-0c2d");
        let mut changes = Vec::new();
        for (id, stage, n) in [
            ("web-1", Stage::Checks, "1"),
            ("web-2", Stage::Build, "2"),
            ("web-3", Stage::Checks, "3"),
            ("web-4", Stage::Build, "4"),
            ("web-5", Stage::Done, "5"),
        ] {
            let mut c = Card::new(id.into(), "web", "A card", Mode::Full, 1, 10);
            (c.stage, c.head) = (stage, Some(mork_types::Sha::new(head(n))));
            if id == "web-2" {
                let next_difficulty = mork_types::choice::Difficulty::parse("3.0").unwrap();
                c.gates.rollover = Some(mork_types::card::PendingRollover { next_difficulty, handoff: "h".into() });
            }
            if id == "web-3" {
                c.retired.push(verify3.into());
            }
            changes.push(Change::PutCard(Box::new(c)));
        }
        store.commit(&changes, &[], 1).unwrap();
        // Live: web-1 mid plat verify, web-2 holding a mismatch on its rollover, web-3 a retired verify, web-4 a failed
        // stamp; landed: web-5 with settled plat jobs, a closed mismatch ask and plat apply owed.
        let gates = [
            ("web-1", "$.gates.plat_verifying", json!(head("1"))),
            (
                "web-2",
                "$.gates.plat_mismatch",
                json!({"head": head("2"), "ask": "web-2/plat-mismatch/1", "findings": ["f"]}),
            ),
            ("web-3", "$.gates.plat_verifying", json!(head("3"))),
            ("web-4", "$.failed_job", json!({"purpose": "plat-approve", "card": "web-4", "deliverable": 1})),
        ];
        for (id, path, v) in gates {
            let sql = "UPDATE entities SET data = json_set(data, ?1, json(?2)) WHERE kind = 'card' AND id = ?3";
            store.conn.execute(sql, [path, &v.to_string(), id]).unwrap();
        }
        let jobs = [
            plat_job(verify1, "running", &json!({"purpose": "plat-verify", "card": "web-1", "ends": [head("1")]})),
            plat_job(verify3, "running", &json!({"purpose": "plat-verify", "card": "web-3", "ends": [head("3")]})),
            plat_job(
                "20261207-110000-web-5-plat-verify-0e3f",
                "settled",
                &json!({"purpose": "plat-verify", "card": "web-5", "ends": [head("5")]}),
            ),
            plat_job(
                "20261207-100000-web-5-plat-approve-1a2b",
                "settled",
                &json!({"purpose": "plat-approve", "card": "web-5", "deliverable": 1}),
            ),
        ];
        for row in jobs {
            store.conn.execute("INSERT INTO jobs (id, status, settled_ms, data) VALUES (?1, ?2, 3, ?3)", row).unwrap();
        }
        let apply = json!({"purpose": "plat-apply", "card": "web-5", "ends": [head("5")], "keep": true}).to_string();
        let entities = [
            ["owed-work", &apply, &apply],
            ["ask", "web-2/plat-mismatch/1", &plat_ask("web-2/plat-mismatch/1", true)],
            ["ask", "web-5/plat-mismatch/1", &plat_ask("web-5/plat-mismatch/1", false)],
        ];
        for row in entities {
            store.conn.execute("INSERT INTO entities (kind, id, data) VALUES (?1, ?2, ?3)", row).unwrap();
        }
        let message = OrchestratorWhat::Message {
            place: "web-2".into(),
            card: None,
            from: "engine".into(),
            text: "kept".into(),
            request: false,
        };
        let kept = OrchestratorEvent { seq: 3, time: 0, project: "web".into(), what: message };
        let lines = [
            json!({"seq": 1, "time": 0, "project": "web", "event": "ask-opened", "kind": "plat-mismatch"}),
            json!({"seq": 2, "time": 0, "project": "web", "event": "opinion", "ask": {"kind": "plat-mismatch"}}),
            serde_json::to_value(&kept).unwrap(),
        ];
        for line in lines {
            let sql = "INSERT INTO pa_events (seq, project, data) VALUES (?1, 'web', ?2)";
            store.conn.execute(sql, rusqlite::params![line["seq"].as_i64(), line.to_string()]).unwrap();
        }
        store.conn.pragma_update(None, "user_version", 72).unwrap();
        drop(store);
        let store = Store::open(&db, "test").unwrap();
        assert_eq!(store.version, crate::store::schema::NEWEST);
        let state = store.load().unwrap();
        let bundle = |id: &str| {
            let w = Purpose::Bundle { card: id.into(), base_in: None, recover: None, refresh: None, writer: None };
            w.key()
        };
        let mut owed = store.conn.prepare("SELECT id FROM entities WHERE kind = 'owed-work' ORDER BY id").unwrap();
        let owed: Vec<String> = owed.query_map([], |r| r.get(0)).unwrap().collect::<Result<_, _>>().unwrap();
        assert_eq!(owed, [bundle("web-1"), bundle("web-2"), bundle("web-5")]);
        let pending: Vec<bool> = ["web-1", "web-2", "web-3"].map(|c| state.cards[c].gates.built_pending).into();
        assert_eq!(pending, [true, true, false]);
        assert!(state.cards["web-2"].gates.rollover.is_some());
        assert_eq!(state.cards["web-4"].failed_job, None);
        assert!(state.asks.is_empty() && state.jobs.is_empty());
        // The landed card's records, as a view or a history search reads them, decode with its plat jobs and ask gone.
        let (_, records) = store.cards_records(&[mork_types::CardId::new("web-5")].into()).unwrap().remove(0);
        assert!(records.jobs.is_empty() && records.asks.is_empty());
        assert_eq!(store.events_after(&"web".into(), 0, 10).unwrap(), [kept]);
        std::fs::remove_dir_all(dir).unwrap();
    }
}

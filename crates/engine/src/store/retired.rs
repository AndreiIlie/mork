// fac-312 removed the standalone researchers: an older state's transcripts stay, its research
// records are rows no build reads, and its runtime records are skipped as it loads, never resumed.

use std::collections::BTreeSet;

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

/// The version whose upgrade deletes plat's work, asks and stream lines, moving on the cards waiting on them (fac-960).
pub(super) const PLAT_GONE: u32 = 73;

const PLAT_WORK: &str = "('plat-check', 'plat-approve', 'plat-verify', 'plat-amend', 'plat-apply')";

// INVARIANT: no purpose or ask kind decodes plat's, so these rows would stop a load, an ended card's reads or an
// orchestrator's stream. The cards caught waiting on plat move on first, as if plat never ran.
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

// One plat job owed or unsettled: its purpose, its card, the head its ends close on, and its id once recorded.
struct PlatWork {
    purpose: String,
    card: String,
    last: Option<String>,
    job: Option<String>,
}

// The last of a plat purpose's end commits: the head it verifies or applies.
fn last_end(purpose: &Value) -> Option<&str> {
    purpose.get("ends").and_then(Value::as_array)?.last()?.as_str()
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
            let last = last_end(&v).map(str::to_owned);
            out.push(PlatWork { purpose: text("purpose"), card: text("card"), last, job });
        }
    }
    Ok(out)
}

// The cards whose builder's writable turn hasn't settled: a bundle now would read its clone mid-turn.
fn writing(tx: &Transaction<'_>) -> super::Result<BTreeSet<String>> {
    let sql = "SELECT json_extract(data, '$.owner') FROM jobs
               WHERE status <> 'settled' AND json_extract(data, '$.checkout_writer') = 1";
    let mut stmt = tx.prepare(sql)?;
    let mut out = BTreeSet::new();
    for owner in stmt.query_map([], |r| r.get::<_, String>(0))? {
        out.extend(owner?.split('/').next().map(str::to_owned));
    }
    Ok(out)
}

// How a caught card moves on: a landed one's bundle removes its clone; a live one's head is taken as a `built`, by a
// bundle owed at once or by a stopped card's `resume`.
#[derive(Clone, Copy, PartialEq)]
enum Move {
    Landed,
    Owed,
    Resume,
}

fn move_on(tx: &Transaction<'_>) -> super::Result<usize> {
    let work = plat_work(tx)?;
    let writing = writing(tx)?;
    let applying: Vec<&str> = work.iter().filter(|w| w.purpose == "plat-apply").map(|w| w.card.as_str()).collect();
    let mut stmt = tx.prepare(
        "SELECT id, data FROM entities WHERE kind = 'card' AND (json_extract(data, '$.gates.plat_mismatch') IS NOT NULL
             OR json_extract(data, '$.gates.plat_verifying') IS NOT NULL
             OR json_extract(data, '$.gates.rollover') IS NOT NULL OR id IN (SELECT value FROM json_each(?1)))",
    )?;
    let rows =
        stmt.query_map([serde_json::to_string(&applying)?], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
    let mut caught = Vec::new();
    for row in rows {
        let (id, data) = row?;
        let c: Value = serde_json::from_str(&data)?;
        let mine: Vec<&PlatWork> = work.iter().filter(|w| w.card == id).collect();
        if let Some(how) = waiting(&c, &mine, writing.contains(&id)) {
            caught.push((id, how));
        }
    }
    let mut changed = 0;
    for (id, how) in caught {
        changed += moved(tx, &id, how)?;
    }
    Ok(changed)
}

// Whether the card waits on plat, and how it moves on: a landed one on plat apply; a live one on its head's held
// mismatch or its head's verify.
fn waiting(c: &Value, work: &[&PlatWork], writing: bool) -> Option<Move> {
    let stage = c.get("stage").and_then(Value::as_str);
    if stage == Some("done") && work.iter().any(|w| w.purpose == "plat-apply") {
        return Some(Move::Landed);
    }
    let head = c.get("head").and_then(Value::as_str).filter(|_| !matches!(stage, Some("done" | "closed")))?;
    if !held(c, head) && !verifying(c, head, work) {
        return None;
    }
    if c.get("paused").and_then(Value::as_bool) == Some(true) {
        return Some(Move::Resume);
    }
    // A builder writing its clone submits its head by its own `built`, as on a held card's join; any other end waits.
    (!writing).then_some(Move::Owed)
}

// Its head's mismatch held (its ask, or its amend owed, running or stopped), or the rollover a stop kept on closing
// that ask, which `resume` would have verified again.
fn held(c: &Value, head: &str) -> bool {
    let gate = |key: &str| c.pointer(&format!("/gates/{key}")).filter(|v| !v.is_null());
    gate("plat_mismatch/head").and_then(Value::as_str) == Some(head)
        || gate("checks_waiting").and_then(Value::as_str) == Some(head) && gate("rollover").is_some()
}

// Its head's current verify: owed or running and not retired, or failed, cut or stopped until `resume`.
fn verifying(c: &Value, head: &str, work: &[&PlatWork]) -> bool {
    let retired = |job: &str| c.get("retired").and_then(Value::as_array).is_some_and(|r| r.iter().any(|x| x == job));
    let current = |w: &&PlatWork| {
        w.purpose == "plat-verify" && w.last.as_deref() == Some(head) && !w.job.as_deref().is_some_and(retired)
    };
    let failed = c.get("failed_job").filter(|f| f["purpose"] == "plat-verify").and_then(last_end) == Some(head);
    c.pointer("/gates/plat_verifying").and_then(Value::as_str) == Some(head) && (work.iter().any(current) || failed)
}

fn moved(tx: &Transaction<'_>, id: &str, how: Move) -> super::Result<usize> {
    let w = Purpose::Bundle { card: CardId::new(id), base_in: None, recover: None, refresh: None, writer: None };
    if how != Move::Landed {
        let sql = "UPDATE entities SET data = json_set(data, '$.gates.built_pending', json('true'))
                   WHERE kind = 'card' AND id = ?1";
        tx.execute(sql, [id])?;
    }
    match how {
        Move::Landed | Move::Owed => super::write_change(tx, &Change::PutOwedWork(w))?,
        // A stopped job's work waits as the card's failed job, which `resume` runs again.
        Move::Resume => {
            let sql =
                "UPDATE entities SET data = json_set(data, '$.failed_job', json(?2)) WHERE kind = 'card' AND id = ?1";
            tx.execute(sql, [id, &serde_json::to_string(&w)?])?;
        }
    }
    Ok(1)
}

/// The version whose upgrade moves every card saved at the old Delegated level to Self-sustained (fac-962).
pub(super) const LEVELS_SHIFTED: u32 = 74;

// INVARIANT: before 74 `delegated` alone gave a card's asks to its orchestrator; from 74 that takes `self_sustained`
// too. Live or ended, such a card keeps giving them; Off cards and those already self-sustained keep their rows.
pub(super) fn shift_levels(tx: &Transaction<'_>) -> rusqlite::Result<usize> {
    tx.execute(
        "UPDATE entities SET data = json_set(data, '$.self_sustained', json('true'))
             WHERE kind = 'card' AND json_extract(data, '$.delegated') = 1
                 AND json_extract(data, '$.self_sustained') IS NOT 1",
        [],
    )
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

    // A job row as a version 72 state kept it: a plat one's purpose is no longer decoded.
    fn job_row(id: &str, owner: &str, status: &str, purpose: &serde_json::Value) -> serde_json::Value {
        let spec = serde_json::json!({"format": 1, "id": id, "kind": "check", "owner": owner, "argv": [], "cwd": "/",
                                      "mounts": [], "env": {}, "ports": null, "wall": "full", "mork_bin": "mork",
                                      "bwrap": "bwrap", "created_ms": 2});
        let settled = (status == "settled").then(|| serde_json::json!({"outcome": "applied"}));
        serde_json::json!({"id": id, "kind": "check", "owner": owner, "spec": spec, "stdin": "", "io_files": {},
                           "status": status, "settled": settled, "settled_ms": null, "stop_requested": false,
                           "io_copies": {}, "limits_at": 0, "purpose": purpose})
    }

    fn plat_job(id: &str, status: &str, purpose: &serde_json::Value) -> [String; 3] {
        let owner = purpose["card"].as_str().unwrap().to_owned() + "/" + purpose["purpose"].as_str().unwrap();
        [id.to_owned(), status.to_owned(), job_row(id, &owner, status, purpose).to_string()]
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
        use mork_core::views::journal::{Anchor, Read};
        use mork_types::orchestrator::{OrchestratorEvent, OrchestratorWhat};
        use mork_types::work::Purpose;
        use serde_json::json;
        let dir = std::env::temp_dir().join(format!("mork-state-v72-{}", crate::random::uuid().unwrap()));
        std::fs::create_dir(&dir).unwrap();
        let db = dir.join("state.db");
        let mut store = Store::open(&db, "test").unwrap();
        let head = |n: &str| n.repeat(40);
        let (verify1, verify3) = ("20261207-120000-web-1-plat-verify-0a1b", "20261207-120000-web-3-plat-verify-0c2d");
        let turn9 = "20261207-130000-web-9-builder-0f4e";
        let mut changes = Vec::new();
        for (id, stage, n) in [
            ("web-1", Stage::Checks, "1"),
            ("web-2", Stage::Build, "2"),
            ("web-3", Stage::Checks, "3"),
            ("web-4", Stage::Build, "4"),
            ("web-5", Stage::Done, "5"),
            ("web-6", Stage::Build, "6"),
            ("web-7", Stage::Checks, "7"),
            ("web-8", Stage::Build, "8"),
            ("web-9", Stage::Build, "9"),
        ] {
            let mut c = Card::new(id.into(), "web", "A card", Mode::Full, 1, 10);
            (c.stage, c.head) = (stage, Some(mork_types::Sha::new(head(n))));
            c.paused = matches!(id, "web-6" | "web-8");
            if matches!(id, "web-2" | "web-6") {
                let next_difficulty = mork_types::choice::Difficulty::parse("3.0").unwrap();
                c.gates.rollover = Some(mork_types::card::PendingRollover { next_difficulty, handoff: "h".into() });
            }
            if id == "web-6" {
                c.gates.checks_waiting = c.head.clone();
            }
            if id == "web-3" {
                c.retired.push(verify3.into());
            }
            changes.push(Change::PutCard(Box::new(c)));
        }
        store.commit(&changes, &[], 1).unwrap();
        // Live: 1 mid verify, 2 held on its rollover, 3 a retired verify, 4 a failed stamp, 6 stopped on its ask, 7 a
        // failed verify, 8 stopped mid amend, 9 held while its builder writes; landed: 5, its plat apply owed.
        let mismatch = |n: &str| json!({"head": head(n), "ask": format!("web-{n}/plat-mismatch/1"), "findings": ["f"]});
        let gates = [
            ("web-1", "$.gates.plat_verifying", json!(head("1"))),
            ("web-2", "$.gates.plat_mismatch", mismatch("2")),
            ("web-3", "$.gates.plat_verifying", json!(head("3"))),
            ("web-4", "$.failed_job", json!({"purpose": "plat-approve", "card": "web-4", "deliverable": 1})),
            ("web-7", "$.gates.plat_verifying", json!(head("7"))),
            ("web-7", "$.failed_job", json!({"purpose": "plat-verify", "card": "web-7", "ends": [head("7")]})),
            ("web-8", "$.gates.plat_mismatch", mismatch("8")),
            ("web-8", "$.failed_job", json!({"purpose": "plat-amend", "card": "web-8", "deliverable": 1})),
            ("web-9", "$.gates.plat_mismatch", mismatch("9")),
        ];
        for (id, path, v) in gates {
            let sql = "UPDATE entities SET data = json_set(data, ?1, json(?2)) WHERE kind = 'card' AND id = ?3";
            store.conn.execute(sql, [path, &v.to_string(), id]).unwrap();
        }
        let mut turn = job_row(turn9, "web-9/builder", "running", &serde_json::Value::Null);
        (turn["kind"], turn["spec"]["kind"], turn["checkout_writer"]) = (json!("turn"), json!("turn"), json!(true));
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
            [turn9.to_owned(), "running".to_owned(), turn.to_string()],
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
        // A job's start and run rows name only the job, as the journal keeps them.
        let events = [
            ("job.intent", json!({"job": verify1, "kind": "check"})),
            ("job.running", json!({"job": verify1})),
            ("job.intent", json!({"job": turn9, "agent": "web-9/builder"})),
        ];
        for (kind, data) in events {
            let sql = "INSERT INTO events (time, card, kind, data) VALUES (1, NULL, ?1, ?2)";
            store.conn.execute(sql, [kind, &data.to_string()]).unwrap();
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
        let bundle =
            |id: &str| Purpose::Bundle { card: id.into(), base_in: None, recover: None, refresh: None, writer: None };
        let mut owed = store.conn.prepare("SELECT id FROM entities WHERE kind = 'owed-work' ORDER BY id").unwrap();
        let owed: Vec<String> = owed.query_map([], |r| r.get(0)).unwrap().collect::<Result<_, _>>().unwrap();
        assert_eq!(owed, ["web-1", "web-2", "web-5", "web-7"].map(|c| bundle(c).key()));
        let live = ["web-1", "web-2", "web-3", "web-6", "web-7", "web-8", "web-9"];
        let pending: Vec<bool> = live.map(|c| state.cards[c].gates.built_pending).into();
        assert_eq!(pending, [true, true, false, true, true, true, false]);
        assert!(state.cards["web-2"].gates.rollover.is_some() && state.cards["web-6"].gates.rollover.is_some());
        // A stopped card's bundle waits for its `resume`; a writing builder's own reply submits its head or not.
        let failed: Vec<Option<Purpose>> =
            ["web-4", "web-6", "web-7", "web-8", "web-9"].map(|c| state.cards[c].failed_job.clone()).into();
        assert_eq!(failed, [None, Some(bundle("web-6")), None, Some(bundle("web-8")), None]);
        assert!(state.asks.is_empty());
        assert_eq!(state.jobs.keys().map(|j| j.as_str()).collect::<Vec<_>>(), [turn9]);
        // The landed card's records, as a view or a history search reads them, decode with its plat jobs and ask gone.
        let (_, records) = store.cards_records(&[mork_types::CardId::new("web-5")].into()).unwrap().remove(0);
        assert!(records.jobs.is_empty() && records.asks.is_empty());
        assert_eq!(store.events_after(&"web".into(), 0, 10).unwrap(), [kept]);
        // web-1's journal still shows its deleted verify's start and run; the turn's row stays cardless.
        let read = Read { card: "web-1".into(), count: 10, anchor: Anchor::Before(i64::MAX), kinds: Vec::new() };
        let page = store.history_journal(None, &read).unwrap().unwrap();
        let kinds: Vec<&str> =
            page["history.journal"]["rows"].as_array().unwrap().iter().map(|r| r["kind"].as_str().unwrap()).collect();
        assert_eq!(kinds, ["job.intent", "job.running"]);
        let cardless: i64 =
            store.conn.query_row("SELECT count(*) FROM events WHERE card IS NULL", [], |r| r.get(0)).unwrap();
        assert_eq!(cardless, 1);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    // why: a failed database operation fails this test.
    #[allow(clippy::unwrap_used)]
    fn a_version_73_state_opens_at_74_with_its_delegated_cards_self_sustained() {
        let dir = std::env::temp_dir().join(format!("mork-state-v73-{}", crate::random::uuid().unwrap()));
        std::fs::create_dir(&dir).unwrap();
        let db = dir.join("state.db");
        let mut store = Store::open(&db, "test").unwrap();
        // A live and an ended card at the old Delegated level, an Off card and one already Self-sustained.
        let saved = [
            ("web-1", Stage::Build, (true, false)),
            ("web-2", Stage::Done, (true, false)),
            ("web-3", Stage::Build, (false, false)),
            ("web-4", Stage::Build, (true, true)),
        ];
        let put = |(id, stage, _): (&str, Stage, (bool, bool))| {
            let mut c = Card::new(id.into(), "web", "A card", Mode::Full, 1, 10);
            c.stage = stage;
            Change::PutCard(Box::new(c))
        };
        store.commit(&saved.map(put), &[], 1).unwrap();
        // The level fields as an older build stored them, which `Card` no longer holds (fac-982), and its auto row.
        for (id, _, (delegated, self_sustained)) in saved {
            let sql = "UPDATE entities SET data = json_set(data, '$.delegated', json(?2), '$.self_sustained', json(?3))
                 WHERE kind = 'card' AND id = ?1";
            let (d, s) = (delegated.to_string(), self_sustained.to_string());
            store.conn.execute(sql, rusqlite::params![id, d, s]).unwrap();
        }
        let auto = "INSERT INTO entities (kind, id, data) VALUES ('auto', 'web', '{\"project\":\"web\",\"on\":true}')";
        store.conn.execute(auto, []).unwrap();
        let rows = |store: &Store, ids: &str| {
            let sql = format!("SELECT data FROM entities WHERE kind = 'card' AND id IN ({ids}) ORDER BY id");
            let mut stmt = store.conn.prepare(&sql).unwrap();
            stmt.query_map([], |r| r.get(0)).unwrap().collect::<Result<Vec<String>, _>>().unwrap()
        };
        let untouched = rows(&store, "'web-3', 'web-4'");
        store.conn.pragma_update(None, "user_version", 73).unwrap();
        drop(store);
        let store = Store::open(&db, "test").unwrap();
        assert_eq!(store.version, crate::store::schema::NEWEST);
        let shifted = |row: &String| serde_json::from_str::<serde_json::Value>(row).unwrap()["self_sustained"] == true;
        assert!(rows(&store, "'web-1', 'web-2'").iter().all(shifted), "live or ended, a Delegated card is shifted");
        assert_eq!(rows(&store, "'web-3', 'web-4'"), untouched);
        // A state that still holds the level fields and an auto row loads: nothing reads them.
        let state = store.load().unwrap();
        assert_eq!(state.cards.len(), 3, "the three live cards load");
        std::fs::remove_dir_all(dir).unwrap();
    }
}

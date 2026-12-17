// A state below `schema::DRAINED` was written under the delegation levels: this build takes it over only with nothing
// live, so the build that wrote it finishes its own work (fac-982).

use rusqlite::Connection;

const LIVE: [&str; 4] = [
    "SELECT 'card ' || id || ' (' || json_extract(data, '$.stage') || ')' FROM entities
         WHERE kind = 'card' AND json_extract(data, '$.stage') NOT IN ('done', 'closed') ORDER BY id",
    "SELECT 'the held triage of ' || id FROM entities
         WHERE kind = 'card' AND json_type(data, '$.triage') = 'object' ORDER BY id",
    "SELECT 'open ask ' || id FROM entities WHERE kind = 'ask' AND json_extract(data, '$.open') ORDER BY id",
    "SELECT 'unsettled job ' || id FROM jobs WHERE status <> 'settled' ORDER BY id",
];

/// What a state still holds live: its live cards, held triages, open asks and unsettled jobs, each named.
/// Reads the stored JSON alone, so a row this build no longer decodes is still counted.
pub fn live_work(conn: &Connection) -> rusqlite::Result<Vec<String>> {
    let mut out = Vec::new();
    for sql in LIVE {
        let mut stmt = conn.prepare(sql)?;
        for name in stmt.query_map([], |r| r.get::<_, String>(0))? {
            out.push(name?);
        }
    }
    Ok(out)
}

/// The live work of the state file at `path`, read-only: `None` when a build takes it over as it is (no file, a new
/// state, or one already at `DRAINED`), else its version and what it holds.
pub fn undrained(path: &std::path::Path) -> super::Result<Option<(u32, Vec<String>)>> {
    if !path.exists() {
        return Ok(None);
    }
    let conn = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let version: u32 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
    if version == 0 || version >= super::schema::DRAINED {
        return Ok(None);
    }
    let what = live_work(&conn)?;
    Ok((!what.is_empty()).then_some((version, what)))
}

/// Why a build leaves an undrained state to the build that wrote it; `readers` are the other builds that read it.
pub fn reason(found: u32, what: &[String], readers: &[String]) -> String {
    let names = if readers.is_empty() { "none here".to_owned() } else { readers.join(", ") };
    format!(
        "the state is at version {found} and still holds work begun under the previous workflow: {}. This build takes \
         it over only once that work is finished or closed. Builds that read it: {names}. Use the previous build's own \
         executable to pin it from Mork home (use its full commit): ./builds/<commit>/mork pin <commit>. Start \
         that build and reload once nothing is live.",
        what.join(", ")
    )
}

#[cfg(test)]
// why: a failed database operation fails these tests.
#[allow(clippy::unwrap_used)]
pub(crate) mod tests {
    use mork_core::state::Change;
    use mork_types::card::{Card, Mode, Stage};
    use rusqlite::params;
    use serde_json::json;

    use super::super::{Store, StoreError, schema};

    // A version 75 state with one landed card as an older build kept it, then `seed`'s rows.
    fn old_state(seed: impl FnOnce(&Store)) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("mork-state-drain-{}", crate::random::uuid().unwrap()));
        std::fs::create_dir(&dir).unwrap();
        let db = dir.join("state.db");
        let mut store = Store::open(&db, "test").unwrap();
        let mut c = Card::new("web-1".into(), "web", "A card", Mode::Full, 1, 10);
        c.stage = Stage::Done;
        store.commit(&[Change::PutCard(Box::new(c))], &[], 1).unwrap();
        let legacy = json!({"next_difficulty": "backend=3.0", "handoff": "h"}).to_string();
        let sql = "UPDATE entities SET data = json_set(data, '$.delegated', json('true'), '$.self_sustained',
                       json('true'), '$.gates.rollover', json(?1)) WHERE kind = 'card'";
        store.conn.execute(sql, [legacy]).unwrap();
        let auto = "INSERT INTO entities (kind, id, data) VALUES ('auto', 'web', '{\"project\":\"web\",\"on\":true}')";
        store.conn.execute(auto, []).unwrap();
        use mork_types::ask::{Ask, AskKind, Color};
        let mut ask =
            Ask::new("web-1/answer/1".into(), "web-1", Some("web-1".into()), AskKind::Answer, Color::Red, "?");
        (ask.open, ask.given) = (false, true);
        put(&store, "ask", "web-1/answer/1", &serde_json::to_value(ask).unwrap());
        seed(&store);
        store.conn.execute("DELETE FROM meta WHERE key = 'migrated_by'", []).unwrap();
        store.conn.pragma_update(None, "user_version", 75).unwrap();
        db
    }

    pub(crate) fn with_open_ask() -> std::path::PathBuf {
        old_state(|s| put(s, "ask", "ask-1", &json!({"open": true})))
    }

    fn put(store: &Store, kind: &str, id: &str, data: &serde_json::Value) {
        let sql = "INSERT OR REPLACE INTO entities (kind, id, data) VALUES (?1, ?2, ?3)";
        store.conn.execute(sql, params![kind, id, data.to_string()]).unwrap();
    }

    #[test]
    fn each_kind_of_live_work_alone_leaves_a_version_75_state_untouched() {
        type Seed = fn(&Store);
        let cases: [(Seed, &str); 4] = [
            (|s| put(s, "card", "web-2", &json!({"stage": "build"})), "card web-2 (build)"),
            (|s| put(s, "ask", "web-1/merge/1", &json!({"open": true})), "open ask web-1/merge/1"),
            (
                |s| put(s, "card", "web-3", &json!({"stage": "closed", "triage": {"round": 2}})),
                "the held triage of web-3",
            ),
            (
                |s| {
                    let sql = "INSERT INTO jobs (id, status, settled_ms, data) VALUES ('j-1', 'running', NULL, '{}')";
                    s.conn.execute(sql, []).unwrap();
                },
                "unsettled job j-1",
            ),
        ];
        for (seed, name) in cases {
            let db = old_state(seed);
            let before = std::fs::read(&db).unwrap();
            match Store::open(&db, "test") {
                Err(StoreError::Live { found: 75, what }) => assert_eq!(what, [name]),
                other => panic!("{name}: {:?}", other.map(|s| s.version)),
            }
            assert_eq!(std::fs::read(&db).unwrap(), before, "{name}: the file is as its build left it");
            assert_eq!(super::undrained(&db).unwrap(), Some((75, vec![name.to_owned()])));
            let why = super::reason(75, &[name.to_owned()], &["abc1234".to_owned()]);
            assert!(why.contains(name) && why.contains("version 75") && why.contains("read it: abc1234"), "{why}");
            std::fs::remove_dir_all(db.parent().unwrap()).unwrap();
        }
    }

    #[test]
    fn a_drained_version_75_state_opens_at_the_newest_with_its_completed_records() {
        let db = old_state(|_| {});
        assert_eq!(super::undrained(&db).unwrap(), None);
        let store = Store::open(&db, "test").unwrap();
        assert_eq!((store.version, schema::DRAINED), (schema::NEWEST, 76));
        store.load().unwrap();
        let (_, records) = store.cards_records(&[mork_types::CardId::new("web-1")].into()).unwrap().remove(0);
        assert_eq!(records.card.unwrap().gates.rollover.as_deref(), Some("h"));
        assert!(records.asks.iter().any(|a| a.given && !a.open));
        // The current version holds live work as any state does.
        put(&store, "card", "web-2", &json!({"stage": "build"}));
        drop(store);
        assert_eq!(super::undrained(&db).unwrap(), None);
        assert_eq!(Store::open(&db, "test").unwrap().version, schema::NEWEST);
        std::fs::remove_dir_all(db.parent().unwrap()).unwrap();
    }
}

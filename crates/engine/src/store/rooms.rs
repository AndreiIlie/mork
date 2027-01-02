// The PA rooms' own tables. One command reads, is decided and writes inside one transaction, which ends before its answer
// is given, so an answer that is lost has always been saved.

mod page;

use std::collections::{BTreeMap, BTreeSet};

use mork_core::rooms::Ruling;
use mork_core::state::State;
use mork_types::pa_room::{
    Decided, DraftRow, ENTRY, Kept, Next, Noted, PointRow, Raised, Records, RequestState, Room, RoomEvent, RoomReading,
    RoomRequest, SentDraft, Spoken, Wanted, Write,
};
use mork_types::protocol::ErrorBody;
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::de::DeserializeOwned;
use serde_json::Value;

use super::{Result, Store, schema};

/// The most requests of unknown outcome one take lists.
const UNKNOWN: i64 = 100;

impl Store {
    pub(super) fn load_rooms(&self, s: &mut State) -> Result<()> {
        if self.version < schema::ROOMS {
            return Ok(());
        }
        let mut stmt = self.conn.prepare("SELECT id, title, projects FROM rooms")?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            let room = Room { id: r.get(0)?, title: r.get(1)?, projects: json(r, 2)? };
            s.rooms.insert(room.id.clone(), room);
        }
        Ok(())
    }

    /// Decides one command on the room's records and writes what it rules, all or nothing.
    pub(crate) fn room_command(
        &self,
        room: &str,
        wanted: &Wanted,
        rule: impl FnOnce(&Records) -> std::result::Result<Ruling, ErrorBody>,
    ) -> Result<std::result::Result<Ruling, ErrorBody>> {
        let tx = self.conn.unchecked_transaction()?;
        let ruling = match rule(&records(&tx, room, wanted)?) {
            Ok(r) => r,
            Err(e) => return Ok(Err(e)),
        };
        for w in &ruling.writes {
            write(&tx, room, w)?;
        }
        tx.commit()?;
        Ok(Ok(ruling))
    }

    /// The reading position the operator last saved.
    pub(crate) fn room_reading(&self, room: &str) -> Result<Option<Value>> {
        let sql = "SELECT r.reading, m.seq FROM rooms r \
                   LEFT JOIN room_messages m ON m.room = r.id AND m.id = json_extract(r.reading, '$.message') \
                   WHERE r.id = ?1 AND r.reading IS NOT NULL";
        let read = |r: &Row<'_>| Ok((r.get::<_, String>(0)?, r.get::<_, Option<i64>>(1)?));
        let Some((data, seq)) = self.conn.query_row(sql, [room], read).optional()? else { return Ok(None) };
        let mut v: Value = serde_json::from_str(&data)?;
        v["seq"] = seq.into();
        Ok(Some(v))
    }
}

#[cfg(test)]
impl Store {
    pub(crate) fn in_memory() -> Self {
        let conn = Connection::open_in_memory().unwrap();
        let tx = conn.unchecked_transaction().unwrap();
        schema::create(&tx).unwrap();
        tx.commit().unwrap();
        Self { conn, path: ":memory:".into(), version: schema::NEWEST }
    }

    /// The state as version 97 left it, upgraded as a start upgrades it.
    pub(crate) fn upgraded_from_97(mut self) -> Self {
        for table in ["s", "_messages", "_requests", "_drafts", "_points", "_decisions", "_entries"] {
            self.conn.execute(&format!("DROP TABLE room{table}"), []).unwrap();
        }
        self.version = 97;
        assert!(self.load().unwrap().rooms.is_empty());
        let tx = self.conn.unchecked_transaction().unwrap();
        super::upgrade::run(&tx, 97, "test").unwrap();
        tx.commit().unwrap();
        self.version = schema::NEWEST;
        self
    }

    /// The tables, outside the rooms' own, that hold `words`.
    pub(crate) fn tables_with(&self, words: &str) -> Vec<&'static str> {
        let holds = |t: &&str| {
            let sql = format!("SELECT count(*) FROM {t} WHERE instr(data, ?1) > 0");
            self.conn.query_row(&sql, [words], |r| r.get::<_, i64>(0)).unwrap() > 0
        };
        ["messages", "events", "entities", "actions", "jobs", "pa_events"].into_iter().filter(holds).collect()
    }
}

fn json<T: DeserializeOwned>(r: &Row<'_>, column: usize) -> Result<T> {
    Ok(serde_json::from_str(&r.get::<_, String>(column)?)?)
}

fn optional_json<T: DeserializeOwned>(r: &Row<'_>, column: usize) -> Result<Option<T>> {
    Ok(r.get::<_, Option<String>>(column)?.map(|d| serde_json::from_str(&d)).transpose()?)
}

fn number(r: &Row<'_>, column: usize) -> Result<u64> {
    Ok(u64::try_from(r.get::<_, i64>(column)?).unwrap_or(0))
}

fn to_sql(n: u64) -> i64 {
    i64::try_from(n).unwrap_or(i64::MAX)
}

// A row whose first four columns are its id, number, hash and data.
fn kept<T: DeserializeOwned>(r: &Row<'_>) -> Result<Kept<T>> {
    let hash = r.get::<_, Option<String>>(2)?.unwrap_or_default();
    Ok(Kept { id: r.get(0)?, seq: number(r, 1)?, hash, data: json(r, 3)? })
}

// A row of a request's number, id, project, state and data.
fn request(r: &Row<'_>) -> Result<RoomRequest> {
    let state: RequestState = serde_json::from_value(Value::String(r.get(3)?))?;
    let project = r.get::<_, Option<String>>(2)?.map(Into::into);
    Ok(RoomRequest { id: r.get(1)?, seq: number(r, 0)?, project, state, moves: json(r, 4)? })
}

fn read<T>(
    conn: &Connection,
    sql: &str,
    room: &str,
    ids: &BTreeSet<String>,
    row: impl Fn(&Row<'_>) -> Result<T>,
) -> Result<BTreeMap<String, T>> {
    let mut found = BTreeMap::new();
    let mut stmt = conn.prepare_cached(sql)?;
    for id in ids {
        if let Some(r) = stmt.query([room, id])?.next()? {
            found.insert(id.clone(), row(r)?);
        }
    }
    Ok(found)
}

fn records(conn: &Connection, room: &str, w: &Wanted) -> Result<Records> {
    let kept_sql =
        |table: &str, more: &str| format!("SELECT id, seq, hash, data{more} FROM {table} WHERE room = ?1 AND id = ?2");
    let message = |r: &Row<'_>| Ok((kept::<Spoken>(r)?, optional_json::<SentDraft>(r, 4)?));
    let point = |r: &Row<'_>| Ok(PointRow { kept: kept::<Raised>(r)?, decision: r.get(4)? });
    let draft = |r: &Row<'_>| Ok(DraftRow { revision: number(r, 0)?, data: json(r, 1)?, cleared_by: r.get(2)? });
    let requests = "SELECT seq, id, project, state, data FROM room_requests WHERE room = ?1 AND id = ?2";
    let drafts = "SELECT revision, data, cleared_by FROM room_drafts WHERE room = ?1 AND slot = ?2";
    Ok(Records {
        messages: read(conn, &kept_sql("room_messages", ", draft"), room, &w.messages, message)?,
        requests: read(conn, requests, room, &w.requests, request)?,
        points: read(conn, &kept_sql("room_points", ", decision"), room, &w.points, point)?,
        decisions: read(conn, &kept_sql("room_decisions", ""), room, &w.decisions, kept::<Decided>)?,
        entries: read(conn, &kept_sql("room_entries", ""), room, &w.entries, kept::<Noted>)?,
        drafts: read(conn, drafts, room, &w.drafts, draft)?,
        unknown: if w.unknown { unknown(conn, room)? } else { Default::default() },
        next: Next {
            message: next(conn, "room_messages", room)?,
            point: next(conn, "room_points", room)?,
            decision: next(conn, "room_decisions", room)?,
            entry: next(conn, "room_entries", room)?,
        },
    })
}

fn next(conn: &Connection, table: &str, room: &str) -> Result<u64> {
    let sql = format!("SELECT coalesce(max(seq), 0) + 1 FROM {table} WHERE room = ?1");
    let n: i64 = conn.prepare_cached(&sql)?.query_row([room], |r| r.get(0))?;
    Ok(u64::try_from(n).unwrap_or(1))
}

fn unknown(conn: &Connection, room: &str) -> Result<(Vec<String>, u64)> {
    let handed = "FROM room_requests WHERE room = ?1 AND state = 'handed' AND state IN ('saved', 'handed')";
    let mut stmt = conn.prepare_cached(&format!("SELECT id {handed} ORDER BY seq LIMIT ?2"))?;
    let ids = stmt.query_map(params![room, UNKNOWN], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
    let n: i64 = conn.prepare_cached(&format!("SELECT count(*) {handed}"))?.query_row([room], |r| r.get(0))?;
    Ok((ids, u64::try_from(n).unwrap_or(0)))
}

fn write(conn: &Connection, room: &str, w: &Write) -> Result<()> {
    match w {
        Write::Room(r, now) => {
            conn.execute(
                "INSERT INTO rooms (id, title, projects, created_ms) VALUES (?1, ?2, ?3, ?4) \
                 ON CONFLICT (id) DO UPDATE SET title = excluded.title, projects = excluded.projects",
                params![r.id, r.title, serde_json::to_string(&r.projects)?, now],
            )?;
        }
        Write::Reading(r) => write_reading(conn, r)?,
        Write::Draft(slot, d) => write_draft(conn, room, slot, d)?,
        Write::Message(m, draft) => {
            let draft = draft.map(|d| serde_json::to_string(&d)).transpose()?;
            conn.execute(
                "INSERT INTO room_messages (room, seq, id, hash, data, draft) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![room, to_sql(m.seq), m.id, m.hash, serde_json::to_string(&m.data)?, draft],
            )?;
        }
        Write::Request(r) => {
            let project = r.project.as_ref().map(|p| p.as_str());
            conn.execute(
                "INSERT INTO room_requests (room, id, seq, project, state, data) VALUES (?1, ?2, ?3, ?4, ?5, ?6) \
                 ON CONFLICT (room, id) DO UPDATE SET state = excluded.state, data = excluded.data",
                params![room, r.id, to_sql(r.seq), project, r.state.as_str(), serde_json::to_string(&r.moves)?],
            )?;
        }
        Write::Point(p) => add(conn, "room_points", room, p)?,
        Write::Decision(d) => add(conn, "room_decisions", room, d)?,
        Write::Settled(point, decision) => {
            let sql = "UPDATE room_points SET decision = ?3 WHERE room = ?1 AND id = ?2";
            conn.execute(sql, [room, point, decision])?;
        }
        Write::Entry(e) => add(conn, "room_entries", room, e)?,
    }
    Ok(())
}

fn add<T: serde::Serialize>(conn: &Connection, table: &str, room: &str, k: &Kept<T>) -> Result<()> {
    conn.execute(
        &format!("INSERT INTO {table} (room, seq, id, hash, data) VALUES (?1, ?2, ?3, ?4, ?5)"),
        params![room, to_sql(k.seq), k.id, k.hash, serde_json::to_string(&k.data)?],
    )?;
    Ok(())
}

fn write_reading(conn: &Connection, r: &RoomReading) -> Result<()> {
    let data = serde_json::json!({
        "message": r.message, "offset": r.offset, "following": r.following.unwrap_or(false),
    });
    conn.execute("UPDATE rooms SET reading = ?2 WHERE id = ?1", params![r.room, data.to_string()])?;
    Ok(())
}

fn write_draft(conn: &Connection, room: &str, slot: &str, d: &DraftRow) -> Result<()> {
    conn.execute(
        "INSERT INTO room_drafts (room, slot, seq, revision, data, cleared_by) \
         VALUES (?1, ?2, (SELECT coalesce(max(seq), 0) + 1 FROM room_drafts WHERE room = ?1), ?3, ?4, ?5) \
         ON CONFLICT (room, slot) DO UPDATE SET revision = excluded.revision, data = excluded.data, \
         cleared_by = excluded.cleared_by",
        params![room, slot, to_sql(d.revision), serde_json::to_string(&d.data)?, d.cleared_by],
    )?;
    Ok(())
}

/// Stores an event of a room's coordination in the transaction of the change it tells.
pub(super) fn add_event(tx: &rusqlite::Transaction<'_>, e: &RoomEvent) -> Result<()> {
    let seq = next(tx, "room_entries", &e.room)?;
    tx.execute(
        "INSERT INTO room_entries (room, seq, id, data) VALUES (?1, ?2, ?3, ?4)",
        params![e.room, to_sql(seq), format!("{ENTRY}{seq}"), serde_json::to_string(&e.data)?],
    )?;
    Ok(())
}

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

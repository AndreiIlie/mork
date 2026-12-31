// What must drain before upgrade: all live work below `schema::DRAINED` (fac-982), container reports below
// `schema::REPORT_CLONES` (fac-1034), live cards with a mock below `schema::MOCKS_GONE`, host work below `HOST_GONE`.

use rusqlite::Connection;

const LIVE: [&str; 4] = [
    "SELECT 'card ' || id || ' (' || json_extract(data, '$.stage') || ')' FROM entities
         WHERE kind = 'card' AND json_extract(data, '$.stage') NOT IN ('done', 'closed') ORDER BY id",
    "SELECT 'the held triage of ' || id FROM entities
         WHERE kind = 'card' AND json_type(data, '$.triage') = 'object' ORDER BY id",
    "SELECT 'open ask ' || id FROM entities WHERE kind = 'ask' AND json_extract(data, '$.open') ORDER BY id",
    "SELECT 'unsettled job ' || id FROM jobs WHERE status <> 'settled' ORDER BY id",
];

const PRE_89_REPORTS: [&str; 6] = [
    "SELECT 'report ' || id || ' (' || json_extract(data, '$.stage') || ')' FROM entities
         WHERE kind = 'card' AND json_extract(data, '$.mode') = 'report'
           AND COALESCE(json_extract(data, '$.contained'), 0) = 1
           AND json_extract(data, '$.stage') NOT IN ('done', 'closed')
         ORDER BY id",
    "SELECT 'retiring seat ' || a.id || ' of report ' || c.id
         FROM entities a
         JOIN entities c ON c.kind = 'card' AND c.id = substr(a.id, 1, instr(a.id, '/') - 1)
         WHERE a.kind = 'agent' AND json_extract(a.data, '$.retiring') IS NOT NULL
           AND json_extract(c.data, '$.mode') = 'report'
           AND COALESCE(json_extract(c.data, '$.contained'), 0) = 1
         ORDER BY a.id",
    "SELECT 'container ' || ct.id || ' of report ' || c.id
         FROM entities ct
         JOIN entities c ON c.kind = 'card' AND c.id = json_extract(ct.data, '$.card')
         WHERE ct.kind = 'container' AND json_extract(c.data, '$.mode') = 'report'
         ORDER BY ct.id",
    "SELECT 'unsettled job ' || j.id || ' of report ' || c.id
         FROM jobs j
         JOIN entities c ON c.kind = 'card'
           AND c.id = COALESCE(
               json_extract(j.data, '$.purpose.card'),
               substr(json_extract(j.data, '$.owner'), 1, instr(json_extract(j.data, '$.owner'), '/') - 1)
           )
         WHERE j.status <> 'settled'
           AND json_extract(c.data, '$.mode') = 'report'
           AND COALESCE(json_extract(c.data, '$.contained'), 0) = 1
         ORDER BY j.id",
    "SELECT 'owed work ' || w.id || ' of report ' || c.id
         FROM entities w
         JOIN entities c ON c.kind = 'card' AND c.id = json_extract(w.data, '$.card')
         WHERE w.kind = 'owed-work'
           AND json_extract(c.data, '$.mode') = 'report'
           AND COALESCE(json_extract(c.data, '$.contained'), 0) = 1
         ORDER BY w.id",
    "SELECT 'pending action ' || a.id || ' (' || json_extract(a.data, '$.what.kind') || ') of report ' || c.id
         FROM actions a
         JOIN entities c ON c.kind = 'card' AND c.id = json_extract(a.data, '$.what.card')
         WHERE a.status IN ('pending', 'started', 'held')
           AND COALESCE(json_extract(a.data, '$.cancelled'), 0) = 0
           AND json_extract(c.data, '$.mode') = 'report'
           AND (COALESCE(json_extract(c.data, '$.contained'), 0) = 1
                OR json_extract(a.data, '$.what.kind') = 'remove-container')
         ORDER BY a.id",
];

// A landing can still fail and send its card back to its builder and reviewers, so every live stage counts.
const LIVE_MOCKS: [&str; 1] = ["SELECT 'card ' || id || ' (' || json_extract(data, '$.stage') || '), whose mock is '
             || json_extract(data, '$.mock.step') FROM entities
         WHERE kind = 'card' AND json_extract(data, '$.mode') = 'full'
           AND json_extract(data, '$.stage') NOT IN ('done', 'closed')
           AND json_extract(data, '$.mock.step') IN ('open', 'approved')
         ORDER BY id"];

// An ended card's owed work and retiring seats count: no later build reads its clone or closes its seats.
const HOST_WORK: [&str; 5] = [
    "SELECT 'card ' || id || ' (' || json_extract(data, '$.stage') || '), which runs on the host' FROM entities
         WHERE kind = 'card' AND json_extract(data, '$.stage') NOT IN ('done', 'closed')
           AND COALESCE(json_extract(data, '$.contained'), 0) = 0
         ORDER BY id",
    "SELECT 'the Docker Sandbox of ' || id FROM entities WHERE kind = 'sandbox' ORDER BY id",
    "SELECT 'unsettled host job ' || id FROM jobs
         WHERE status <> 'settled' AND json_extract(data, '$.spec.container') IS NULL
           AND COALESCE(json_extract(data, '$.spec.argv[1]'), '') NOT IN ('container-candidate', 'container-build')
         ORDER BY id",
    "SELECT 'owed host work (' || json_extract(w.data, '$.purpose') || ') of card ' || c.id
         FROM entities w
         JOIN entities c ON c.kind = 'card' AND c.id = json_extract(w.data, '$.card')
         WHERE w.kind = 'owed-work' AND COALESCE(json_extract(c.data, '$.contained'), 0) = 0
           AND json_extract(c.data, '$.stage') IN ('done', 'closed')
         ORDER BY w.id",
    "SELECT 'retiring host seat ' || a.id
         FROM entities a
         JOIN entities c ON c.kind = 'card' AND c.id = substr(a.id, 1, instr(a.id, '/') - 1)
         WHERE a.kind = 'agent' AND json_extract(a.data, '$.retiring') IS NOT NULL
           AND COALESCE(json_extract(c.data, '$.contained'), 0) = 0
           AND json_extract(c.data, '$.stage') IN ('done', 'closed')
         ORDER BY a.id",
];

fn query_all(conn: &Connection, queries: &[&str]) -> rusqlite::Result<Vec<String>> {
    let mut out = Vec::new();
    for sql in queries {
        let mut stmt = conn.prepare(sql)?;
        for name in stmt.query_map([], |r| r.get::<_, String>(0))? {
            out.push(name?);
        }
    }
    Ok(out)
}

/// What a state still holds live: its live cards, held triages, open asks and unsettled jobs, each named.
/// Reads the stored JSON alone, so a row this build no longer decodes is still counted.
pub fn live_work(conn: &Connection) -> rusqlite::Result<Vec<String>> {
    query_all(conn, &LIVE)
}

/// Live or winding-down container report work in a state from before `schema::REPORT_CLONES`.
pub fn live_contained_reports(conn: &Connection) -> rusqlite::Result<Vec<String>> {
    query_all(conn, &PRE_89_REPORTS)
}

/// Live full cards whose mock is open or approved, in a state from before `schema::MOCKS_GONE`.
pub fn live_mocks(conn: &Connection) -> rusqlite::Result<Vec<String>> {
    query_all(conn, &LIVE_MOCKS)
}

/// Work in a state at `version` that must drain on its previous build before this build takes it over.
pub fn blocking(conn: &Connection, version: u32) -> rusqlite::Result<Vec<String>> {
    use super::schema::{DRAINED, HOST_GONE, MOCKS_GONE, REPORT_CLONES};
    if version == 0 || version >= HOST_GONE {
        return Ok(Vec::new());
    }
    let mut what = Vec::new();
    if version < DRAINED {
        what = live_work(conn)?;
        if !what.is_empty() {
            return Ok(what);
        }
    }
    if version < REPORT_CLONES {
        what.extend(live_contained_reports(conn)?);
    }
    if version < MOCKS_GONE {
        what.extend(live_mocks(conn)?);
    }
    what.extend(query_all(conn, &HOST_WORK)?);
    Ok(what)
}

/// The blocking work of the state file at `path`, read-only: `None` when a build takes it over as it is (no file, a
/// new state, or one with nothing to drain), else its version and what it holds.
pub fn undrained(path: &std::path::Path) -> super::Result<Option<(u32, Vec<String>)>> {
    if !path.exists() {
        return Ok(None);
    }
    let conn = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let version: u32 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
    let what = blocking(&conn, version)?;
    Ok((!what.is_empty()).then_some((version, what)))
}

/// Why a build leaves an undrained state to the build that wrote it; `readers` are the other builds that read it.
pub fn reason(found: u32, what: &[String], readers: &[String]) -> String {
    let names = if readers.is_empty() { "none here".to_owned() } else { readers.join(", ") };
    if found < super::schema::DRAINED {
        return format!(
            "the state is at version {found} and still holds work begun under the previous workflow: {}. This build \
             takes it over only once that work is finished or closed. Builds that read it: {names}. Use the previous \
             build's own executable to pin it from Mork home (use its full commit): ./builds/<commit>/mork pin \
             <commit>. Start that build and reload once nothing is live.",
            what.join(", ")
        );
    }
    format!(
        "the state is at version {found} and still holds work that only its previous build can finish: {}. On that \
         build, land or close each card named, finish or close each report named, and let every job, owed work, seat, \
         sandbox and cleanup named end, then retry. Builds that read it: {names}. Use the previous build's own executable to pin it from Mork home (use its full commit): \
         ./builds/<commit>/mork pin <commit>.",
        what.join(", ")
    )
}

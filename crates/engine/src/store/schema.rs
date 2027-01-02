//! A state older than `OLDEST` needs an archived build that can upgrade it (2.3).

use rusqlite::Transaction;

/// The oldest version this build opens for writing, after the rename migrations (fac-747).
pub const OLDEST: u32 = 55;

/// Raise it before storing anything that an older build can't read. Owed work is keyed by its own JSON: dropping or renaming
/// a field of `Purpose` needs a step in `upgrade` too, or the old row is owed again at every start.
pub const NEWEST: u32 = 99;

/// The first version without the delegation levels: an older state is taken over only with nothing live.
pub const DRAINED: u32 = 76;

/// The first version whose container reports use private seat clones: an older state with one live or winding down
/// waits for that report to finish and clean up on its previous build.
pub const REPORT_CLONES: u32 = 89;

/// The first version without mocks: an older state with a live card whose mock is open or approved waits for that card
/// to land or close on its previous build, which alone can show its seats that mock.
pub const MOCKS_GONE: u32 = 93;

/// The first version whose seats and project commands all ran, or run, in containers: an older state with live work on
/// the host or in a sandbox waits for that work to end on its previous build.
pub const HOST_GONE: u32 = 96;

/// The first version with the PA rooms' tables. A state read before its upgrade has none.
pub const ROOMS: u32 = 98;

/// The first version whose full cards run their install, checks and suite in verification containers alone.
pub const VERIFIED_APART: u32 = 99;

const V31: &str = "
CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE jobs (id TEXT PRIMARY KEY, status TEXT NOT NULL, settled_ms INTEGER, data TEXT NOT NULL);
CREATE TABLE actions (id TEXT PRIMARY KEY, natural_key TEXT NOT NULL UNIQUE, status TEXT NOT NULL, data TEXT NOT NULL);
CREATE TABLE events (seq INTEGER PRIMARY KEY AUTOINCREMENT, time INTEGER NOT NULL, card TEXT, kind TEXT NOT NULL, data TEXT NOT NULL);
CREATE TABLE entities (kind TEXT NOT NULL, id TEXT NOT NULL, data TEXT NOT NULL, PRIMARY KEY (kind, id));
CREATE TABLE messages (seq INTEGER PRIMARY KEY, place TEXT NOT NULL, data TEXT NOT NULL);
CREATE TABLE pa_events (seq INTEGER PRIMARY KEY, data TEXT NOT NULL, project TEXT);
CREATE INDEX events_card ON events (card, seq);
CREATE INDEX messages_place ON messages (place, seq);
CREATE INDEX events_kind_time ON events (kind, time);
CREATE INDEX pa_events_project ON pa_events (project, seq);
INSERT INTO meta (key, value) VALUES ('revision', '0');
";

// The conversation and drafts stay out of every table that history, search, the journal and the records read.
const PA_ROOMS: &str = "
CREATE TABLE IF NOT EXISTS rooms (id TEXT PRIMARY KEY, title TEXT NOT NULL, projects TEXT NOT NULL, created_ms INTEGER NOT NULL, reading TEXT);
CREATE TABLE IF NOT EXISTS room_messages (room TEXT NOT NULL, seq INTEGER NOT NULL, id TEXT NOT NULL, hash TEXT NOT NULL, data TEXT NOT NULL, draft TEXT, PRIMARY KEY (room, seq), UNIQUE (room, id));
CREATE TABLE IF NOT EXISTS room_requests (room TEXT NOT NULL, id TEXT NOT NULL, seq INTEGER NOT NULL, project TEXT, state TEXT NOT NULL, data TEXT NOT NULL, PRIMARY KEY (room, id));
CREATE TABLE IF NOT EXISTS room_drafts (room TEXT NOT NULL, slot TEXT NOT NULL, seq INTEGER NOT NULL, revision INTEGER NOT NULL, data TEXT NOT NULL, cleared_by TEXT, PRIMARY KEY (room, slot));
CREATE TABLE IF NOT EXISTS room_points (room TEXT NOT NULL, seq INTEGER NOT NULL, id TEXT NOT NULL, hash TEXT NOT NULL, data TEXT NOT NULL, decision TEXT, PRIMARY KEY (room, seq), UNIQUE (room, id));
CREATE TABLE IF NOT EXISTS room_decisions (room TEXT NOT NULL, seq INTEGER NOT NULL, id TEXT NOT NULL, hash TEXT NOT NULL, data TEXT NOT NULL, PRIMARY KEY (room, seq), UNIQUE (room, id));
CREATE TABLE IF NOT EXISTS room_entries (room TEXT NOT NULL, seq INTEGER NOT NULL, id TEXT NOT NULL, hash TEXT, data TEXT NOT NULL, PRIMARY KEY (room, seq), UNIQUE (room, id));
CREATE INDEX IF NOT EXISTS room_requests_unfinished ON room_requests (room, seq) WHERE state IN ('saved', 'handed');
";

pub(super) const STARTUP_INDEXES: &str = "
CREATE INDEX IF NOT EXISTS jobs_id_settled_ms ON jobs (id, settled_ms);
CREATE INDEX IF NOT EXISTS jobs_unsettled ON jobs (id) WHERE status <> 'settled';
CREATE INDEX IF NOT EXISTS jobs_owner ON jobs (json_extract(data, '$.owner'), id, settled_ms);
CREATE INDEX IF NOT EXISTS actions_id_key_status ON actions (id, natural_key, status);
";

/// Creates the newest version's tables, the baseline's, in an empty database.
pub fn create(tx: &Transaction<'_>) -> rusqlite::Result<()> {
    tx.execute_batch(V31)?;
    create_rooms(tx)
}

/// Adds the PA rooms' tables, which change nothing an older version stored.
pub fn create_rooms(tx: &Transaction<'_>) -> rusqlite::Result<()> {
    tx.execute_batch(PA_ROOMS)
}

//! A state older than `OLDEST` needs an archived build that can upgrade it (2.3).

use rusqlite::Transaction;

/// The oldest version this build opens for writing, after the rename migrations (fac-747).
pub const OLDEST: u32 = 55;

/// Raise it before storing anything that an older build can't read. Owed work is keyed by its own JSON: dropping or renaming
/// a field of `Purpose` needs a step in `upgrade` too, or the old row is owed again at every start.
pub const NEWEST: u32 = 97;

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

pub(super) const STARTUP_INDEXES: &str = "
CREATE INDEX IF NOT EXISTS jobs_id_settled_ms ON jobs (id, settled_ms);
CREATE INDEX IF NOT EXISTS jobs_unsettled ON jobs (id) WHERE status <> 'settled';
CREATE INDEX IF NOT EXISTS jobs_owner ON jobs (json_extract(data, '$.owner'), id, settled_ms);
CREATE INDEX IF NOT EXISTS actions_id_key_status ON actions (id, natural_key, status);
";

/// Creates the newest version's tables, the baseline's, in an empty database.
pub fn create(tx: &Transaction<'_>) -> rusqlite::Result<()> {
    tx.execute_batch(V31)
}

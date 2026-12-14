//! The store (2.1): one SQLite database, `state.db`, with one writer, the engine. WAL mode,
//! `synchronous = FULL`, foreign keys on. The only place `rusqlite` appears (1.12.2).

pub mod drain;
mod history;
mod inline_asks;
mod journal;
mod journal_read;
mod kept;
mod live;
mod lookback;
mod memory;
mod notes;
mod orchestrators;
mod quality;
mod retired;
mod routing;
pub mod schema;

use std::path::{Path, PathBuf};

use mork_core::decide::Journal;
use mork_core::state::{Change, State};
use mork_types::ask::Ask;
use mork_types::card::Card;
use mork_types::lease::Lease;
use mork_types::state::{Agent, Place};
use mork_types::usage::Limit;
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};

/// What went wrong opening or writing the state.
#[derive(Debug)]
pub enum StoreError {
    Sql(rusqlite::Error),
    Json(serde_json::Error),
    /// The state's version isn't one this build reads.
    Version {
        found: u32,
        oldest: u32,
        newest: u32,
    },
    Io(std::io::Error),
    /// A state from before `schema::DRAINED` still holds live work, named in `what`: nothing was written.
    Live {
        found: u32,
        what: Vec<String>,
    },
}

impl std::fmt::Display for StoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Sql(e) => write!(f, "state: {e}"),
            Self::Json(e) => write!(f, "state: a record that isn't valid: {e}"),
            Self::Version { found, oldest, newest } if oldest == newest => {
                write!(f, "state: version {found}, but this build requires version {newest}")
            }
            Self::Version { found, oldest, newest } => {
                write!(f, "state: version {found}, but this build reads {oldest} to {newest}")
            }
            Self::Io(e) => write!(f, "state: {e}"),
            Self::Live { found, what } => write!(f, "state: version {found} still holds {}", what.join(", ")),
        }
    }
}

impl From<rusqlite::Error> for StoreError {
    fn from(e: rusqlite::Error) -> Self {
        Self::Sql(e)
    }
}
impl From<serde_json::Error> for StoreError {
    fn from(e: serde_json::Error) -> Self {
        Self::Json(e)
    }
}

pub type Result<T> = std::result::Result<T, StoreError>;

/// One event of the journal: time, card, kind, data.
pub type JournalRow = (i64, Option<String>, String, serde_json::Value);

/// The open state.
#[derive(Debug)]
pub struct Store {
    conn: Connection,
    pub path: PathBuf,
    pub version: u32,
}

pub(crate) struct StoredJobStatus {
    pub kind: String,
    pub settled_ms: Option<i64>,
    pub outcome: Option<String>,
}

fn configure(conn: &Connection) -> Result<()> {
    conn.pragma_update(None, "journal_mode", "WAL")?;
    conn.pragma_update(None, "synchronous", "FULL")?;
    conn.pragma_update(None, "foreign_keys", "ON")?;
    Ok(())
}

/// The state's version (`user_version`) of a database file, read-only.
pub fn peek_version(path: &Path) -> Result<Option<u32>> {
    if !path.exists() {
        return Ok(None);
    }
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let v: u32 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
    Ok(Some(v))
}

fn set_meta_in(tx: &rusqlite::Transaction<'_>, key: &str, value: &str) -> Result<()> {
    tx.execute(
        "INSERT INTO meta (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![key, value],
    )?;
    Ok(())
}

impl Store {
    /// Opens a supported state for writing or creates one at the newest version (2.1.5).
    /// `build` is the commit `meta` records as creating it (2.2.5).
    pub fn open(path: &Path, build: &str) -> Result<Self> {
        let mut conn = Connection::open(path)?;
        conn.busy_timeout(std::time::Duration::from_secs(10))?;
        let mut version: u32 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
        let wrong = StoreError::Version { found: version, oldest: schema::OLDEST, newest: schema::NEWEST };
        if version == 0 {
            // A state older than any version: not an empty file to start.
            let tables: i64 = conn.query_row("SELECT count(*) FROM sqlite_master", [], |r| r.get(0))?;
            if tables > 0 {
                return Err(wrong);
            }
        } else if !(schema::OLDEST..=schema::NEWEST).contains(&version) {
            return Err(wrong);
        }
        // Checked before any pragma or row is written, so a refused state stays as its own build left it.
        if version != 0 && version < schema::DRAINED {
            let what = drain::live_work(&conn)?;
            if !what.is_empty() {
                return Err(StoreError::Live { found: version, what });
            }
        }
        configure(&conn)?;
        let tx = conn.transaction()?;
        if version < schema::NEWEST {
            if version == 0 {
                schema::create(&tx)?;
                set_meta_in(&tx, "created_by", build)?;
            } else if version < 56 {
                inline_asks::migrate(&tx)?;
            }
            if version != 0 && version < retired::SEATS_GONE {
                retired::drop_old_seats(&tx)?;
            }
            if version != 0 && version < retired::BASELINE_GONE {
                retired::drop_baselines(&tx)?;
            }
            if version != 0 && version < retired::PLAT_GONE {
                retired::drop_plat(&tx)?;
            }
            set_meta_in(&tx, "migrated_by", build)?;
            tx.pragma_update(None, "user_version", schema::NEWEST)?;
            version = schema::NEWEST;
        }
        tx.execute_batch(schema::STARTUP_INDEXES)?;
        tx.commit()?;
        Ok(Self { conn, path: path.to_owned(), version })
    }

    /// Opens a state read-only, as `mork status` and `mork doctor` do with no app. With no
    /// write-ahead log beside it, it opens immutable, so not even a `-wal` file is made (T2.2).
    pub fn open_read_only(path: &Path) -> Result<Self> {
        let wal =
            path.with_file_name(format!("{}-wal", path.file_name().and_then(|n| n.to_str()).unwrap_or("state.db")));
        let conn = if wal.exists() {
            Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?
        } else {
            let uri = format!("file:{}?mode=ro&immutable=1", path.display());
            Connection::open_with_flags(uri, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI)?
        };
        let version: u32 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
        if version > schema::NEWEST {
            return Err(StoreError::Version { found: version, oldest: schema::OLDEST, newest: schema::NEWEST });
        }
        Ok(Self { conn, path: path.to_owned(), version })
    }

    /// Copies the state with `VACUUM INTO` to `backups/state-v<version>-<time>-<why>.db`.
    pub fn backup(&self, dir: &Path, now: i64, why: &str) -> Result<PathBuf> {
        std::fs::create_dir_all(dir).map_err(StoreError::Io)?;
        let dest = dir.join(format!("state-v{}-{now}-{why}.db", self.version));
        if dest.exists() {
            std::fs::remove_file(&dest).map_err(StoreError::Io)?;
        }
        self.conn.execute("VACUUM INTO ?1", params![dest.display().to_string()])?;
        Ok(dest)
    }

    /// A pragma's value, for checks (T2.1).
    pub fn pragma(&self, name: &str) -> Result<String> {
        Ok(self.conn.pragma_query_value(None, name, |r| r.get::<_, rusqlite::types::Value>(0)).map(|v| match v {
            rusqlite::types::Value::Integer(i) => i.to_string(),
            rusqlite::types::Value::Text(t) => t,
            rusqlite::types::Value::Null | rusqlite::types::Value::Real(_) | rusqlite::types::Value::Blob(_) => {
                String::new()
            }
        })?)
    }

    pub fn meta(&self, key: &str) -> Result<Option<String>> {
        Ok(self.conn.query_row("SELECT value FROM meta WHERE key = ?1", params![key], |r| r.get(0)).optional()?)
    }

    /// Sets a meta value outside any change: a backup's or a prune's time. It doesn't
    /// raise the revision (2.1.4).
    pub fn set_meta(&self, key: &str, value: &str) -> Result<()> {
        self.conn.execute(
            "INSERT INTO meta (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    pub fn revision(&self) -> Result<u64> {
        Ok(self.meta("revision")?.and_then(|v| v.parse().ok()).unwrap_or(0))
    }

    fn rows(&self, sql: &str) -> Result<Vec<(String, String)>> {
        let mut stmt = self.conn.prepare(sql)?;
        let rows = stmt.query_map([], |r| {
            let a: rusqlite::types::Value = r.get(0)?;
            let key = match a {
                rusqlite::types::Value::Text(t) => t,
                rusqlite::types::Value::Integer(i) => i.to_string(),
                rusqlite::types::Value::Null | rusqlite::types::Value::Real(_) | rusqlite::types::Value::Blob(_) => {
                    String::new()
                }
            };
            Ok((key, r.get(1)?))
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Commits one transaction (2.1.4, 2.4.1), raising the revision by one when anything changed.
    pub fn commit(&mut self, changes: &[Change], journal: &[Journal], now: i64) -> Result<()> {
        if !changes.iter().any(Change::is_stored) && journal.is_empty() {
            return Ok(());
        }
        let tx = self.conn.transaction()?;
        for c in changes {
            write_change(&tx, c)?;
            kept::change(&tx, c)?;
        }
        for j in journal {
            kept::journal(&tx, j)?;
            tx.execute(
                "INSERT INTO events (time, card, kind, data) VALUES (?1, ?2, ?3, ?4)",
                params![now, j.card, j.kind, j.data.to_string()],
            )?;
        }
        if changes.iter().any(Change::is_stored) {
            tx.execute("UPDATE meta SET value = CAST(value AS INTEGER) + 1 WHERE key = 'revision'", [])?;
        }
        tx.commit()?;
        Ok(())
    }

    /// The jobs settled before `t`, whose folders go (fac-336: ended cards' too).
    pub fn settled_before(&self, t: i64) -> Result<Vec<String>> {
        let mut stmt = self.conn.prepare("SELECT id FROM jobs WHERE status = 'settled' AND settled_ms < ?1")?;
        Ok(stmt.query_map([t], |r| r.get(0))?.collect::<rusqlite::Result<Vec<String>>>()?)
    }

    /// A job's kind, settling time and outcome tag, read without its record (`status --jobs --all`).
    pub(crate) fn job_seen(&self, id: &str) -> Result<Option<StoredJobStatus>> {
        let sql = "SELECT json_extract(data, '$.kind'), CASE WHEN status = 'settled' THEN settled_ms END, \
                   CASE WHEN status = 'settled' THEN json_extract(data, '$.settled.outcome') END \
                   FROM jobs WHERE id = ?1";
        let mut stmt = self.conn.prepare_cached(sql)?;
        Ok(stmt
            .query_row([id], |r| Ok(StoredJobStatus { kind: r.get(0)?, settled_ms: r.get(1)?, outcome: r.get(2)? }))
            .optional()?)
    }

    /// Every job's id, with its settling time once settled: doctor's, which knows ended cards' jobs too (fac-336).
    pub fn jobs_seen(&self) -> Result<Vec<(String, Option<i64>)>> {
        let mut stmt = self.conn.prepare("SELECT id, status, settled_ms FROM jobs")?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get::<_, String>(1)?, r.get::<_, Option<i64>>(2)?)))?;
        let mut jobs = Vec::new();
        for row in rows {
            let (id, status, settled_ms) = row?;
            jobs.push((id, settled_ms.filter(|_| status == "settled")));
        }
        Ok(jobs)
    }

    /// The latest journal event of a kind, if there is one: its time, and its data.
    pub fn last_journaled(&self, kind: &str) -> Result<Option<(i64, serde_json::Value)>> {
        let row: Option<(i64, String)> = self
            .conn
            .query_row("SELECT time, data FROM events WHERE kind = ?1 ORDER BY seq DESC LIMIT 1", params![kind], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .optional()?;
        Ok(row.and_then(|(t, d)| Some((t, serde_json::from_str(&d).ok()?))))
    }
}

fn load_entity(s: &mut State, kind: &str, data: &str) -> Result<()> {
    match kind {
        "agent" => {
            let v: serde_json::Value = serde_json::from_str(data)?;
            if !retired::mocker(&v) {
                let a: Agent = serde_json::from_value(v)?;
                s.agents.insert(a.key.clone(), a);
            }
        }
        "place" => {
            let p: Place = serde_json::from_str(data)?;
            s.places.insert(p.id.clone(), p);
        }
        "card" => {
            let c: Card = serde_json::from_str(data)?;
            s.cards.insert(c.id.clone(), c);
        }
        "ask" => {
            let v: serde_json::Value = serde_json::from_str(data)?;
            if !retired::step_ask(&v) {
                let a: Ask = serde_json::from_value(v)?;
                s.asks.insert(a.id.clone(), a);
            }
        }
        "limit" => {
            let l: Limit = serde_json::from_str(data)?;
            s.limits.insert(l.key(), l);
        }
        "pool-reset" | "claude-reset-cutoff" => load_reset(s, kind, data)?,
        "stance" => {
            let h: mork_types::usage::Held = serde_json::from_str(data)?;
            s.stances.insert(h.pool.clone(), h);
        }
        "lease" => {
            let l: Lease = serde_json::from_str(data)?;
            s.leases.insert(l.id.clone(), l);
        }
        "note" | "note-last" => notes::load(s, kind, data)?,
        "pass" => s.passes.push(serde_json::from_str(data)?),
        "lookback" | "pass-baseline" | "landings" => lookback::load(s, kind, data)?,
        "forge-token" => {
            let (project, why) = serde_json::from_str(data)?;
            s.world.token_refused.insert(project, why);
        }
        "auth-expired" => {
            let (account, stamp) = serde_json::from_str(data)?;
            s.auth_expired.insert(account, stamp);
        }
        "credit-closure" => {
            let (account, model, closure) = serde_json::from_str(data)?;
            s.credit_closures.entry(account).or_default().insert(model, closure);
        }
        "memory-file" | "memory-tally" => memory::load(s, kind, data)?,
        "owed-work" => load_owed_work(s, data)?,
        _ => {}
    }
    Ok(())
}

fn load_owed_work(s: &mut State, data: &str) -> Result<()> {
    let v: serde_json::Value = serde_json::from_str(data)?;
    if !retired::research_purpose(&v) {
        let w: mork_types::work::Purpose = serde_json::from_value(v)?;
        s.owed_work.insert(w.key(), w);
    }
    Ok(())
}

fn write_auth_expired(tx: &rusqlite::Transaction<'_>, account: &str, stamp: Option<&str>) -> Result<()> {
    if let Some(stamp) = stamp {
        put_entity(tx, "auth-expired", account, &serde_json::to_string(&(account, stamp))?)?;
    } else {
        tx.execute("DELETE FROM entities WHERE kind = 'auth-expired' AND id = ?1", params![account])?;
    }
    Ok(())
}

fn write_action(tx: &rusqlite::Transaction<'_>, a: &mork_types::action::Action) -> Result<()> {
    let status = serde_json::to_value(a.status)?.as_str().unwrap_or("").to_owned();
    tx.execute(
        "INSERT OR REPLACE INTO actions (id, natural_key, status, data) VALUES (?1, ?2, ?3, ?4)",
        params![a.id.as_str(), a.key, status, serde_json::to_string(a)?],
    )?;
    Ok(())
}

fn load_reset(s: &mut State, kind: &str, data: &str) -> Result<()> {
    let change = if kind == "pool-reset" {
        Change::PoolReset(serde_json::from_str(data)?)
    } else {
        let (account, at_ms) = serde_json::from_str(data)?;
        Change::PutClaudeResetCutoff { account, at_ms }
    };
    s.apply(&change);
    Ok(())
}

fn write_reset(tx: &rusqlite::Transaction<'_>, change: &Change) -> Result<()> {
    if let Change::PoolReset(reset) = change {
        let id = serde_json::to_string(&(&reset.pool, reset.source))?;
        if reset.at_ms.is_some() {
            put_entity(tx, "pool-reset", &id, &serde_json::to_string(reset)?)?;
        } else {
            tx.execute("DELETE FROM entities WHERE kind = 'pool-reset' AND id = ?1", params![id])?;
        }
    } else if let Change::PutClaudeResetCutoff { account, at_ms } = change {
        put_entity(tx, "claude-reset-cutoff", account, &serde_json::to_string(&(account, at_ms))?)?;
    }
    Ok(())
}

fn write_token(tx: &rusqlite::Transaction<'_>, project: &mork_types::ProjectId, refused: Option<&str>) -> Result<()> {
    if let Some(words) = refused {
        put_entity(tx, "forge-token", project, &serde_json::to_string(&(project, words))?)?;
    } else {
        tx.execute("DELETE FROM entities WHERE kind = 'forge-token' AND id = ?1", params![project.as_str()])?;
    }
    Ok(())
}

fn write_change(tx: &rusqlite::Transaction<'_>, c: &Change) -> Result<()> {
    match c {
        Change::PutAgent(a) => put_entity(tx, "agent", a.key.as_str(), &serde_json::to_string(a)?)?,
        Change::RemoveAgent { key } => {
            tx.execute("DELETE FROM entities WHERE kind = 'agent' AND id = ?1", params![key.as_str()])?;
        }
        Change::PutPlace(p) => put_entity(tx, "place", &p.id, &serde_json::to_string(p)?)?,
        Change::PutJob(j) => {
            let status = serde_json::to_value(&j.status)?.as_str().unwrap_or("").to_owned();
            tx.execute(
                "INSERT OR REPLACE INTO jobs (id, status, settled_ms, data) VALUES (?1, ?2, ?3, ?4)",
                params![j.id.as_str(), status, j.settled_ms, serde_json::to_string(j)?],
            )?;
        }
        Change::PutCard(c) => put_entity(tx, "card", c.id.as_str(), &serde_json::to_string(c)?)?,
        Change::PutAsk(a) => put_entity(tx, "ask", &a.id, &serde_json::to_string(a)?)?,
        Change::PutLimit(l) => put_entity(tx, "limit", &l.key(), &serde_json::to_string(l)?)?,
        Change::PoolReset(_) | Change::PutClaudeResetCutoff { .. } => write_reset(tx, c)?,
        Change::PutStance(h) => put_entity(tx, "stance", &h.pool, &serde_json::to_string(h)?)?,
        Change::RemoveStance { pool } => {
            tx.execute("DELETE FROM entities WHERE kind = 'stance' AND id = ?1", params![pool])?;
        }
        Change::PutAuthExpired { account, stamp } => write_auth_expired(tx, account, Some(stamp))?,
        Change::ClearAuthExpired { account } => write_auth_expired(tx, account, None)?,
        Change::PutCreditClosure { account, model, closure } => put_entity(
            tx,
            "credit-closure",
            &format!("{account}/{model}"),
            &serde_json::to_string(&(account, model, closure))?,
        )?,
        Change::PutAction(a) => write_action(tx, a)?,
        Change::PutLease(l) => put_entity(tx, "lease", &l.id, &serde_json::to_string(l)?)?,
        Change::RemoveLease { id } => {
            tx.execute("DELETE FROM entities WHERE kind = 'lease' AND id = ?1", params![id.as_str()])?;
        }
        Change::AddPass(p) => {
            let id = format!("{}@{}@{}", p.project, p.tree, p.command.join(" "));
            put_entity(tx, "pass", &id, &serde_json::to_string(p)?)?;
        }
        Change::PutLookback(_) | Change::PutLandings { .. } | Change::PutBaseline(_) => lookback::write(tx, c)?,
        Change::PutOwedWork(w) => put_entity(tx, "owed-work", &w.key(), &serde_json::to_string(w)?)?,
        Change::RemoveOwedWork { key } => {
            tx.execute("DELETE FROM entities WHERE kind = 'owed-work' AND id = ?1", params![key])?;
        }
        Change::PutMemoryFile(_) | Change::RemoveMemoryFile { .. } | Change::PutMemoryTally(_) => {
            memory::write(tx, c)?;
        }
        // The token's verdict outlives a restart (3.7.2, M3.2).
        Change::SetTokenRefused { project, refused } => write_token(tx, project, refused.as_deref())?,
        Change::SetBoard { .. } | Change::SetOpenPrs { .. } | Change::SetChecksFolder { .. } => {}
        Change::SetDeepSweepPulses { .. } => {}
        Change::AddOrchestratorEvent(e) => orchestrators::add(tx, e)?,
        Change::PutNote(_) | Change::RemoveNote { .. } => notes::write(tx, c)?,
        Change::AddMessage(m) => {
            tx.execute(
                "INSERT INTO messages (seq, place, data) VALUES (?1, ?2, ?3)",
                params![i64::try_from(m.seq).unwrap_or(i64::MAX), m.place.as_str(), serde_json::to_string(m)?],
            )?;
        }
    }
    Ok(())
}

fn put_entity(tx: &rusqlite::Transaction<'_>, kind: &str, id: &str, data: &str) -> Result<()> {
    tx.execute("INSERT OR REPLACE INTO entities (kind, id, data) VALUES (?1, ?2, ?3)", params![kind, id, data])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{Store, StoreError, schema};

    #[test]
    // why: a failed database operation fails this test.
    #[allow(clippy::unwrap_used)]
    fn auth_expired_stamps_survive_reopen_and_clear() {
        use mork_core::state::Change;
        let db = std::env::temp_dir().join(crate::random::uuid().unwrap());
        Store::open(&db, "test")
            .unwrap()
            .commit(
                &[
                    Change::PutAuthExpired { account: "max".into(), stamp: "s1".into() },
                    Change::PutAuthExpired { account: "team".into(), stamp: "s2".into() },
                ],
                &[],
                1,
            )
            .unwrap();
        let mut store = Store::open(&db, "test").unwrap();
        assert_eq!(store.version, schema::NEWEST);
        let loaded = store.load().unwrap().auth_expired;
        assert_eq!(loaded, [("max".into(), "s1".into()), ("team".into(), "s2".into())].into());
        store.commit(&[Change::ClearAuthExpired { account: "max".into() }], &[], 2).unwrap();
        drop(store);
        let remaining = Store::open(&db, "test").unwrap().load().unwrap().auth_expired;
        assert_eq!(remaining, [("team".into(), "s2".into())].into());
        std::fs::remove_file(db).unwrap();
    }

    #[test]
    // why: a failed database operation fails this test.
    #[allow(clippy::unwrap_used)]
    fn pending_pool_resets_survive_reopen_and_clear_independently() {
        use mork_core::state::Change;
        use mork_types::usage::{PoolReset, ResetEntry, ResetSource::Feed, ResetSource::Manual};
        let db = std::env::temp_dir().join(crate::random::uuid().unwrap());
        let reset = |pool: &str, at_ms| {
            Change::PoolReset(PoolReset { pool: pool.into(), source: Manual, at_ms, note: None, url: None })
        };
        let (note, url) = (Some("banked: reset".to_owned()), Some("https://example.invalid/post".to_owned()));
        let feed = |at_ms| {
            let (note, url) = (note.clone(), url.clone());
            Change::PoolReset(PoolReset { pool: "codex".into(), source: Feed, at_ms, note, url })
        };
        Store::open(&db, "test")
            .unwrap()
            .commit(&[reset("claude a", Some(88)), reset("codex", Some(99)), feed(Some(77))], &[], 1)
            .unwrap();
        let mut store = Store::open(&db, "test").unwrap();
        let loaded = store.load().unwrap().pool_resets;
        assert_eq!(loaded[&("claude a".into(), Manual)].at_ms, 88);
        assert_eq!(loaded[&("codex".into(), Feed)], ResetEntry { at_ms: 77, note: note.clone(), url: url.clone() });
        let cutoff = Change::PutClaudeResetCutoff { account: "a".into(), at_ms: 88 };
        store.commit(&[reset("claude a", None), cutoff, feed(None)], &[], 2).unwrap();
        let state = store.load().unwrap();
        let manual = ResetEntry { at_ms: 99, note: None, url: None };
        assert_eq!(state.pool_resets, [(("codex".into(), Manual), manual)].into());
        assert_eq!(state.claude_reset_cutoffs, [("a".into(), 88)].into());

        store.commit(&[reset("claude a", Some(120))], &[], 3).unwrap();
        store.commit(&[reset("claude a", None)], &[], 4).unwrap();
        drop(store);
        let reopened = Store::open(&db, "test").unwrap().load().unwrap();
        assert_eq!(reopened.pool_resets, state.pool_resets);
        assert_eq!(reopened.claude_reset_cutoffs, state.claude_reset_cutoffs);
        std::fs::remove_file(db).unwrap();
    }

    #[test]
    // why: a failed database operation fails this test.
    #[allow(clippy::unwrap_used)]
    fn pre_cutover_state_can_be_inspected_but_requires_upgrade_for_writes() {
        let dir = std::env::temp_dir().join(format!("mork-state-version-{}", crate::random::uuid().unwrap()));
        std::fs::create_dir(&dir).unwrap();
        let db = dir.join("state.db");
        let store = Store::open(&db, "test").unwrap();
        assert_eq!(store.version, schema::NEWEST);
        let id = "lookback-web-1";
        let mut old = serde_json::to_value(mork_types::card::Card::new(
            id.into(),
            "web",
            "Pulse",
            mork_types::card::Mode::Report,
            1,
            10,
        ))
        .unwrap();
        old["stage"] = serde_json::json!("done");
        old["lookback"] =
            serde_json::json!({"read":"pulse","from":null,"since_ms":0,"ended_since_ms":0,"through":null});
        let cursor = serde_json::json!({"project":"web","read":"pulse","commit":null,"started_ms":0,"ended_ms":5});
        store.conn.execute("INSERT INTO entities VALUES('card', ?1, ?2)", [id, &old.to_string()]).unwrap();
        store.conn.execute("INSERT INTO entities VALUES('lookback','web/pulse',?1)", [cursor.to_string()]).unwrap();
        store.conn.pragma_update(None, "user_version", 57).unwrap();
        drop(store);
        let store = Store::open(&db, "test").unwrap();
        let state = store.load().unwrap();
        let (_, records) = store.cards_records(&[mork_types::CardId::new(id)].into()).unwrap().remove(0);
        let run = records.card.unwrap().lookback.unwrap();
        assert_eq!(run.trigger, mork_types::lookback::Trigger::Manual);
        assert_eq!(run.at_start, None);
        assert_eq!(state.lookbacks["web"][&run.read].ended_ms, 5);
        // A version 56 ask already points at its message. Replaying the old migration would replace that link.
        use mork_types::ask::{Ask, AskKind, Color};
        let mut ask = Ask::new("done".into(), "web-1", Some("web-1".into()), AskKind::Done, Color::Yellow, "Done?");
        (ask.seq, ask.open) = (Some(7), false);
        store.conn.execute("INSERT INTO messages VALUES(7, 'web-1', '{}')", []).unwrap();
        store
            .conn
            .execute("INSERT INTO entities VALUES('ask', 'done', ?1)", [serde_json::to_string(&ask).unwrap()])
            .unwrap();
        store.conn.pragma_update(None, "user_version", 56).unwrap();
        drop(store);
        let store = Store::open(&db, "test").unwrap();
        assert_eq!(store.version, schema::NEWEST);
        let seq: i64 = store
            .conn
            .query_row("SELECT json_extract(data,'$.seq') FROM entities WHERE kind='ask' AND id='done'", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(seq, 7);
        store.conn.pragma_update(None, "user_version", 59).unwrap();
        drop(store);
        let store = Store::open(&db, "test").unwrap();
        assert_eq!(super::peek_version(&db).unwrap(), Some(schema::NEWEST));
        assert!(store.version > 59);
        let future = schema::NEWEST + 1;
        store.conn.pragma_update(None, "user_version", future).unwrap();
        assert!(matches!(Store::open_read_only(&db), Err(StoreError::Version { found, .. }) if found == future));
        store.conn.pragma_update(None, "user_version", 54).unwrap();
        drop(store);

        assert!(matches!(Store::open(&db, "test"), Err(StoreError::Version { found: 54, oldest: 55, .. })));
        assert_eq!(Store::open_read_only(&db).unwrap().version, 54);
        std::fs::remove_dir_all(dir).unwrap();
    }

    // A live card's foreman beside a hand its side posted in an ended match's place.
    fn live_beside(place: &str) -> [mork_core::state::Change; 3] {
        use mork_core::messages::places::Who;
        use mork_core::state::Change;
        use mork_types::card::{Card, Mode};
        use mork_types::reply::Role;
        use mork_types::state::{Message, MessageKind, Sender};
        let card = Card::new("web-1".into(), "web", "Live", Mode::Full, 1, 10);
        let who =
            Who { key: "web-1/foreman".into(), seat: "foreman".into(), role: Role::Foreman, place: "web-1".into() };
        let reply = Message {
            seq: 1,
            place: place.into(),
            time: 5,
            from: Sender::Agent(place.into()),
            to: None,
            kind: MessageKind::Hand,
            headline: "Built".into(),
            text: "Built it again.".into(),
            number: None,
            hand: None,
            images: Vec::new(),
            findings: Vec::new(),
            role: None,
            intent: None,
            delegated: None,
            entries: None,
            choice: None,
        };
        [Change::PutCard(Box::new(card)), Change::PutAgent(mork_core::post::new_agent(&who)), Change::AddMessage(reply)]
    }

    // A settled job as a version 64 state kept it.
    fn settled_job(id: &str, owner: &str, kind: &str) -> serde_json::Value {
        let spec = serde_json::json!({"format": 1, "id": id, "kind": kind, "owner": owner, "argv": [], "cwd": "/",
                                      "mounts": [], "env": {}, "ports": null, "wall": "full", "mork_bin": "mork",
                                      "bwrap": "bwrap", "created_ms": 2});
        serde_json::json!({"id": id, "kind": kind, "owner": owner, "spec": spec, "stdin": "", "io_files": {},
                           "status": "settled", "settled": {"outcome": "applied"}, "settled_ms": 3,
                           "stop_requested": false, "io_copies": {}, "limits_at": 0})
    }

    #[test]
    // why: a failed database operation fails this test.
    #[allow(clippy::unwrap_used)]
    fn a_drained_state_loads_beside_the_retired_match_records_it_kept() {
        use serde_json::json;
        let dir = std::env::temp_dir().join(format!("mork-state-retired-{}", crate::random::uuid().unwrap()));
        std::fs::create_dir(&dir).unwrap();
        let db = dir.join("state.db");
        let place = "arena/match-1/a";
        let mut store = Store::open(&db, "test").unwrap();
        store.commit(&live_beside(place), &[], 1).unwrap();
        // What a version 64 state kept of an ended match: its record, a score row, its seats' place and transcript, and
        // its settled jobs, whose retired fields this build can't decode.
        let mut turn = settled_job("20261120-101500-arena-match-1-a-0a1b", place, "turn");
        turn["spec"]["mask_checkouts"] = json!(["/toolchains"]);
        let mut work = settled_job("20261120-101600-arena-match-1-a-clone-0c2d", "arena/match-1/a/clone", "check");
        work["purpose"] = json!({"purpose": "arena", "id": "match-1", "side": "a", "work": {"work": "clone"}});
        let entity = "INSERT INTO entities (kind, id, data) VALUES (?1, ?2, ?3)";
        store
            .conn
            .execute(entity, ["match", "match-1", &json!({"id": "match-1", "a": {}, "b": {}}).to_string()])
            .unwrap();
        let score = json!({"seat": "builder.ui", "cli": "codex", "elo": 1016.5, "price": 1.75, "matches": 1});
        store.conn.execute(entity, ["score", "builder.ui codex gpt-6.2-sol xhigh", &score.to_string()]).unwrap();
        store.conn.execute(entity, ["place", place, &json!({"id": place, "next_number": 2}).to_string()]).unwrap();
        store.conn.execute("UPDATE messages SET data = json_set(data, '$.role', 'side') WHERE seq = 1", []).unwrap();
        for j in [turn, work] {
            let row = "INSERT INTO jobs (id, status, settled_ms, data) VALUES (?1, 'settled', 3, ?2)";
            store.conn.execute(row, [j["id"].as_str().unwrap(), &j.to_string()]).unwrap();
        }
        drop(store);
        for store in [Store::open(&db, "test").unwrap(), Store::open_read_only(&db).unwrap()] {
            let state = store.load().unwrap();
            assert!(state.cards.contains_key("web-1"));
            assert_eq!(state.agents.keys().map(|k| k.as_str()).collect::<Vec<_>>(), ["web-1/foreman"]);
            assert!(state.jobs.is_empty());
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    // why: a failed database operation fails this test.
    #[allow(clippy::unwrap_used)]
    fn a_job_belongs_to_the_card_its_saved_owner_names() {
        use mork_core::state::Change;
        use mork_types::card::{Card, Mode};
        let dir = std::env::temp_dir().join(format!("mork-state-owners-{}", crate::random::uuid().unwrap()));
        std::fs::create_dir(&dir).unwrap();
        let mut store = Store::open(&dir.join("state.db"), "test").unwrap();
        let live = Card::new("topic".into(), "web", "Live", Mode::Review, 1, 10);
        let mut ended = Card::new("topic-foreman".into(), "web", "Ended", Mode::Review, 1, 10);
        ended.stage = mork_types::card::Stage::Done;
        store.commit(&[Change::PutCard(Box::new(live)), Change::PutCard(Box::new(ended))], &[], 1).unwrap();
        // Both ids flatten to an owner beginning `topic-foreman-`.
        let (mine, theirs) = ("20261120-101500-topic-foreman-0a1b", "20261120-101600-topic-foreman-foreman-0c2d");
        for (id, owner) in [(mine, "topic/foreman"), (theirs, "topic-foreman/foreman")] {
            let row = "INSERT INTO jobs (id, status, settled_ms, data) VALUES (?1, 'settled', 3, ?2)";
            store.conn.execute(row, [id, &settled_job(id, owner, "turn").to_string()]).unwrap();
        }
        let ids = |jobs: &[mork_types::state::Job]| jobs.iter().map(|j| j.id.to_string()).collect::<Vec<_>>();
        for (card, job) in [("topic", mine), ("topic-foreman", theirs)] {
            let records = store.cards_records(&[card.into()].into()).unwrap();
            assert_eq!(ids(&records[0].1.jobs), [job], "{card}");
        }
        let state = store.load().unwrap();
        assert_eq!(state.jobs.keys().map(|k| k.as_str()).collect::<Vec<_>>(), [mine]);
        let plan = "EXPLAIN QUERY PLAN SELECT id FROM jobs WHERE json_extract(data, '$.owner') > ?1 || '/' \
                    AND json_extract(data, '$.owner') < ?1 || '0' ORDER BY id";
        let detail: String = store.conn.query_row(plan, ["topic"], |r| r.get(3)).unwrap();
        assert!(detail.contains("jobs_owner"), "{detail}");
        drop(store);
        std::fs::remove_dir_all(dir).unwrap();
    }
}

// What the Arena reads of landed cards and of its sides' turns (fac-836): the records a task is resolved from, and
// what a side's turns cost and how long they ran.

use mork_types::card::Card;
use rusqlite::{OptionalExtension, params};

use super::{Result, Store};

/// A settled turn's job: its id and when it was made, in milliseconds.
pub type TurnJob = (String, i64);

impl Store {
    /// The records of landed full cards: done, with their latest run's plan and brief.
    pub fn landed_full_cards(&self) -> Result<Vec<Card>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT data FROM entities WHERE kind = 'card'
             AND json_extract(data, '$.mode') = 'full' AND json_extract(data, '$.stage') = 'done'",
        )?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        let mut cards = Vec::new();
        for data in rows {
            cards.push(serde_json::from_str(&data?)?);
        }
        Ok(cards)
    }

    /// When a card last landed.
    pub fn landed_ms(&self, card: &str) -> Result<Option<i64>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT time FROM events INDEXED BY events_card WHERE card = ?1 AND kind = 'card.landed'
             ORDER BY seq DESC LIMIT 1",
        )?;
        Ok(stmt.query_row(params![card], |r| r.get(0)).optional()?)
    }

    /// When a job was made, from its record.
    pub fn job_made_ms(&self, id: &str) -> Result<Option<i64>> {
        let mut stmt =
            self.conn.prepare_cached("SELECT json_extract(data, '$.spec.created_ms') FROM jobs WHERE id = ?1")?;
        Ok(stmt.query_row(params![id], |r| r.get::<_, Option<i64>>(0)).optional()?.flatten())
    }

    /// A seat's turns since `since`: their API cost in millionths, whether any turn's cost went unreported, and each
    /// settled turn's job.
    pub fn seat_spend(&self, agent: &str, since: i64) -> Result<(u64, bool, Vec<TurnJob>)> {
        let mut costs = self.conn.prepare_cached(
            "SELECT json_extract(data, '$.delta'), json_extract(data, '$.unknown') FROM events
             WHERE kind = 'cost' AND time >= ?2 AND json_extract(data, '$.agent') = ?1",
        )?;
        let (mut micros, mut unknown) = (0u64, false);
        for row in costs
            .query_map(params![agent, since], |r| Ok((r.get::<_, Option<i64>>(0)?, r.get::<_, Option<bool>>(1)?)))?
        {
            let (delta, unreported) = row?;
            micros = micros.saturating_add(delta.and_then(|d| u64::try_from(d).ok()).unwrap_or(0));
            unknown |= unreported.unwrap_or(false);
        }
        let mut turns = self.conn.prepare_cached(
            "SELECT id, json_extract(data, '$.spec.created_ms'), settled_ms FROM jobs
             WHERE json_extract(data, '$.owner') = ?1 AND settled_ms IS NOT NULL",
        )?;
        let row = |r: &rusqlite::Row<'_>| Ok((r.get(0)?, r.get::<_, Option<i64>>(1)?, r.get(2)?));
        let mut jobs = Vec::new();
        for turn in turns.query_map(params![agent], row)? {
            let (id, created, settled): (String, Option<i64>, i64) = turn?;
            jobs.push((id, created.unwrap_or(settled)));
        }
        Ok((micros, unknown, jobs))
    }

    /// The recorded board writes of `project` whose record names the board file `name`: every write to that file, by
    /// any card or none, among them, for the caller to match exactly.
    pub fn board_writes_naming(&self, project: &str, name: &str) -> Result<Vec<mork_types::action::Action>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT data FROM actions WHERE substr(natural_key, 1, length(?1)) = ?1 AND instr(data, ?2) > 0",
        )?;
        let mut writes = Vec::new();
        for data in stmt.query_map(params![format!("change-card:{project}:"), name], |r| r.get::<_, String>(0))? {
            writes.push(serde_json::from_str(&data?)?);
        }
        Ok(writes)
    }
}

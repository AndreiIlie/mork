// What the Arena reads of landed cards and of its sides' turns (fac-836): the records a task is resolved from, and
// what a side's turns cost and how long they ran.

use mork_types::card::Card;
use rusqlite::{OptionalExtension, params};

use super::{Result, Store};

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

    /// A seat's turns since `since`: their API cost in millionths, whether any turn's cost went unreported, and their
    /// run time in milliseconds.
    pub fn seat_spend(&self, agent: &str, since: i64) -> Result<(u64, bool, u64)> {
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
            "SELECT settled_ms - json_extract(data, '$.spec.created_ms') FROM jobs
             WHERE json_extract(data, '$.owner') = ?1 AND settled_ms IS NOT NULL",
        )?;
        let mut ms = 0u64;
        for row in turns.query_map(params![agent], |r| r.get::<_, Option<i64>>(0))? {
            ms = ms.saturating_add(row?.and_then(|t| u64::try_from(t).ok()).unwrap_or(0));
        }
        Ok((micros, unknown, ms))
    }
}

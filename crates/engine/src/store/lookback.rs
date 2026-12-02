use mork_core::lifecycle::lookback::{DISMISSED_EVENT, DONE_EVENT, sweep_pulses_after};
use mork_core::maintenance::changelog;
use mork_core::state::{Change, State};
use mork_types::ProjectId;
use mork_types::action::Action;
use mork_types::lookback::Read;
use rusqlite::params;
use serde::Serialize;
use serde_json::{Value, json};

use super::{Result, Store, put_entity};

/// A landing's known bounds and the submitted head that identifies its card's work.
#[derive(Serialize)]
pub(crate) struct Landing {
    pub card: String,
    pub time_ms: i64,
    pub head: Option<String>,
    pub before: Option<String>,
    pub after: Option<String>,
}

impl Store {
    pub(super) fn load_deep_sweep_progress(&self, state: &mut State) -> Result<()> {
        // Journal sequence orders completions and dismissals even when they share a timestamp.
        let sql = "SELECT coalesce(json_extract(data, '$.cursor.project'), json_extract(data, '$.project')),
                          coalesce(json_extract(data, '$.cursor.read'), json_extract(data, '$.read')), kind
                   FROM events WHERE kind IN (?1, ?2) ORDER BY seq";
        let mut stmt = self.conn.prepare(sql)?;
        let mut rows = stmt.query(params![DONE_EVENT, DISMISSED_EVENT])?;
        while let Some(row) = rows.next()? {
            let (Some(project), Some(read)) = (row.get::<_, Option<String>>(0)?, row.get::<_, Option<String>>(1)?)
            else {
                continue;
            };
            let Some(read) = Read::named(&read) else { continue };
            let kind: String = row.get(2)?;
            let project = ProjectId::new(project);
            let count = state.deep_sweep_pulses.get(&project).copied().unwrap_or_default();
            if let Some(count) = sweep_pulses_after(count, &kind, read) {
                state.deep_sweep_pulses.insert(project, count);
            }
        }
        Ok(())
    }

    /// A project's recorded landings, including those whose old records only know the head.
    pub(crate) fn lookback_landings(&self, project: &ProjectId) -> Result<Vec<Landing>> {
        let sql = "SELECT landed.card, landed.time, landed.data, (
                       SELECT json_group_array(json(kept.data)) FROM events AS done
                       JOIN actions AS kept ON kept.id = json_extract(done.data, '$.id')
                       WHERE done.kind = 'action.done' AND done.card = landed.card AND done.time = landed.time
                         AND (kept.natural_key LIKE 'move-base:%' OR kept.natural_key LIKE 'merge:%')
                   ) FROM events AS landed JOIN entities AS card ON card.kind = 'card' AND card.id = landed.card
                   WHERE landed.kind = 'card.landed' AND json_extract(card.data, '$.project') = ?1
                   ORDER BY landed.seq";
        let mut stmt = self.conn.prepare(sql)?;
        let mut rows = stmt.query(params![project.as_str()])?;
        let mut landings = Vec::new();
        while let Some(row) = rows.next()? {
            let card: String = row.get(0)?;
            let time_ms = row.get(1)?;
            let data: Value = serde_json::from_str(&row.get::<_, String>(2)?)?;
            let actions: Vec<Action> = serde_json::from_str(&row.get::<_, String>(3)?)?;
            let (before, after) = changelog::bounds(&data, &actions, &card, time_ms);
            let head = data.get("head").and_then(Value::as_str).map(str::to_owned);
            landings.push(Landing { card, time_ms, head, before, after });
        }
        Ok(landings)
    }

    /// The most frequent tool failures affecting at least two cards in the project's Pulse window.
    pub(crate) fn tool_failures(&self, project: &ProjectId, since: i64, until: i64) -> Result<Vec<Value>> {
        let sql = "SELECT coalesce(json_extract(e.data,'$.cli'),'unknown') AS cli, tool.key,
                     sum(tool.value) AS failures, count(*), count(DISTINCT e.card)
                   FROM events e JOIN entities c ON c.kind='card' AND c.id=e.card,
                     json_each(e.data,'$.tools.by') tool
                   WHERE e.kind='cost' AND e.time>=?1 AND e.time<?2
                     AND json_extract(c.data,'$.project')=?3 AND tool.value>0
                   GROUP BY cli, tool.key HAVING count(DISTINCT e.card)>=2
                   ORDER BY failures DESC, cli, tool.key LIMIT 10";
        let mut stmt = self.conn.prepare(sql)?;
        let rows = stmt.query_map(params![since, until, project.as_str()], |r| {
            Ok(json!({
                "cli":r.get::<_,String>(0)?, "tool":r.get::<_,String>(1)?, "failed":r.get::<_,i64>(2)?,
                "turns":r.get::<_,i64>(3)?, "cards":r.get::<_,i64>(4)?
            }))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The project's cards that landed in the half-open window, each once at its latest landing, in landing order.
    pub(crate) fn landed_between(&self, project: &ProjectId, since: i64, until: i64) -> Result<Vec<(String, i64)>> {
        let sql = "SELECT landed.card, max(landed.time) FROM events AS landed
                   JOIN entities AS card ON card.kind = 'card' AND card.id = landed.card
                   WHERE landed.kind = 'card.landed' AND json_extract(card.data, '$.project') = ?1
                     AND landed.time >= ?2 AND landed.time < ?3
                   GROUP BY landed.card ORDER BY max(landed.seq)";
        let mut stmt = self.conn.prepare(sql)?;
        let rows = stmt.query_map(params![project.as_str(), since, until], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The findings the operator himself declined in the card's triages, with their round and place.
    pub(crate) fn operator_declines(&self, card: &str) -> Result<Vec<Value>> {
        let sql = "SELECT json_extract(t.data, '$.round'), json_extract(f.value, '$.file'),
                          json_extract(f.value, '$.line'), json_extract(f.value, '$.summary')
                   FROM events AS t, json_each(t.data, '$.decline') AS d
                   JOIN entities AS rc ON rc.kind = 'card' AND rc.id = json_extract(t.data, '$.review'),
                   json_each(rc.data, '$.review.raised') AS f
                   WHERE t.card = ?1 AND t.kind = 'review.triaged' AND json_extract(t.data, '$.by') = 'operator'
                     AND json_extract(f.value, '$.n') = d.value
                   ORDER BY t.seq, d.value";
        let mut stmt = self.conn.prepare(sql)?;
        let rows = stmt.query_map(params![card], |r| {
            Ok(json!({
                "round": r.get::<_, i64>(0)?, "file": r.get::<_, String>(1)?,
                "line": r.get::<_, i64>(2)?, "summary": r.get::<_, String>(3)?,
            }))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The operator's own messages in the card's room, oldest first.
    pub(crate) fn operator_said(&self, card: &str) -> Result<Vec<Value>> {
        let sql = "SELECT json_extract(data, '$.time'), json_extract(data, '$.text') FROM messages
                   WHERE place = ?1 AND json_extract(data, '$.from') = 'operator' ORDER BY seq";
        let mut stmt = self.conn.prepare(sql)?;
        let rows = stmt.query_map(params![card], |r| {
            Ok(json!({"time_ms": r.get::<_, i64>(0)?, "text": r.get::<_, String>(1)?}))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Terminal journal entries in the half-open window, with the run that ended even if it reopened.
    pub(crate) fn lookback_ends(&self, project: &ProjectId, since: i64, until: i64) -> Result<Vec<Value>> {
        // Older PR approvals could reopen a done review in merging without a card.start row.
        let sql = "SELECT ended.card, ended.time, ended.seq, json_extract(ended.data, '$.stage'),
                       json_extract(started.data, '$.mode'), coalesce(json_extract(ended.data, '$.run'),
                           json_extract(started.data, '$.run') + (
                               SELECT count(*) FROM events AS prior WHERE json_extract(started.data, '$.mode') = 'review'
                                 AND prior.card = ended.card AND prior.kind = 'card.stage'
                                 AND prior.seq > started.seq AND prior.seq < ended.seq AND json_extract(prior.data, '$.stage') = 'done'
                                 AND (SELECT json_extract(next.data, '$.stage') FROM events AS next
                                      WHERE next.card = ended.card AND next.kind = 'card.stage'
                                        AND next.seq > prior.seq AND next.seq < ended.seq
                                      ORDER BY next.seq LIMIT 1) = 'merging'
                           ))
                   FROM events AS ended JOIN entities AS card ON card.kind = 'card' AND card.id = ended.card
                   LEFT JOIN events AS started ON started.seq = (
                       SELECT start.seq FROM events AS start
                       WHERE start.card = ended.card AND start.kind = 'card.start' AND start.seq < ended.seq
                       ORDER BY start.seq DESC LIMIT 1
                   )
                   WHERE ended.kind = 'card.stage' AND json_extract(card.data, '$.project') = ?1
                     AND ended.time >= ?2 AND ended.time < ?3 AND json_extract(ended.data, '$.stage') IN ('done', 'closed')
                   ORDER BY ended.seq";
        let mut stmt = self.conn.prepare(sql)?;
        let mut rows = stmt.query(params![project.as_str(), since, until])?;
        let mut ends = Vec::new();
        while let Some(row) = rows.next()? {
            let card: String = row.get(0)?;
            let time_ms: i64 = row.get(1)?;
            let seq: i64 = row.get(2)?;
            let stage: String = row.get(3)?;
            let mode: Option<String> = row.get(4)?;
            let run: Option<u32> = row.get(5)?;
            ends.push(json!({"card": card, "ended_ms": time_ms, "seq": seq, "stage": stage, "run": run, "mode": mode}));
        }
        Ok(ends)
    }
}

pub(super) fn load(s: &mut State, kind: &str, data: &str) -> Result<()> {
    match kind {
        "pass-baseline" => {
            s.apply(&Change::PutBaseline(serde_json::from_str(data)?));
        }
        "landings" => {
            let (project, n) = serde_json::from_str(data)?;
            s.landings.insert(project, n);
        }
        "lookback" => {
            let c: mork_types::lookback::Cursor = serde_json::from_str(data)?;
            s.lookbacks.entry(c.project.clone()).or_default().insert(c.read, c);
        }
        _ => {}
    }
    Ok(())
}

pub(super) fn write(tx: &rusqlite::Transaction<'_>, c: &Change) -> Result<()> {
    match c {
        Change::PutLandings { project, count: n } => {
            put_entity(tx, "landings", project, &serde_json::to_string(&(project, n))?)?
        }
        Change::PutBaseline(b) => {
            let id = format!("{}/{}", b.project, b.read.spec().name);
            put_entity(tx, "pass-baseline", &id, &serde_json::to_string(b)?)?;
        }
        Change::PutLookback(c) => {
            let id = format!("{}/{}", c.project, c.read.spec().name);
            put_entity(tx, "lookback", &id, &serde_json::to_string(c)?)?;
        }
        _ => {}
    }
    Ok(())
}

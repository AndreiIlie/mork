use super::{Result, Store};
use mork_core::routing::{WINDOW, observe};
use mork_types::routing::Statistics;

const ROWS:&str = "WITH recent AS (
    SELECT DISTINCT card FROM events WHERE kind IN ('merge.tested','review.verdict','card.landed','card.stage','cost','route','card.closed','suite.result','card.start') AND time>=?1 AND card IS NOT NULL
), links AS (
    SELECT card,json_extract(data,'$.of') AS owner FROM events
    WHERE kind IN ('card.start','review.adopted','review.ended') AND json_extract(data,'$.of') IS NOT NULL
), owners AS (
    SELECT card FROM recent UNION SELECT json_extract(data,'$.fixes.card') FROM events WHERE kind='card.start' AND card IN recent
), subjects AS (
    SELECT card FROM owners UNION SELECT owner FROM links WHERE card IN owners UNION SELECT card FROM links WHERE owner IN owners
)
SELECT seq,time,card,kind,CASE WHEN kind='route' THEN json_object(
    'agent',json_extract(data,'$.agent'),'mode',json_extract(data,'$.mode'),
    'role',json_extract(data,'$.role'),'pick',json_extract(data,'$.pick')) ELSE data END
FROM events INDEXED BY events_card WHERE card IN subjects AND kind IN
('card.start','card.stage','card.closed','suite.result','cost','card.landed','merge.tested','reply','review.adopted','review.ended',
'child.spawned','review.asked','review.verdict','review.resolved','review.findings.withdrawn','build.requested',
'build.submitted','brief.approved','card.rebriefed','challenge.answered','lookback.done','route') ORDER BY seq";

impl Store {
    pub fn routing(&self, now: i64) -> Result<Statistics> {
        let tx = self.conn.unchecked_transaction()?;
        let histories = super::quality::histories(&tx, now.saturating_sub(WINDOW), ROWS)?;
        let mut stats = observe::aggregate(now, &histories);
        drop(histories);
        // Only the routes shown by the command need their candidate scores.
        let mut detail = tx.prepare("SELECT data FROM events WHERE seq=?1")?;
        for (seq, row) in &mut stats.recent {
            let data: String = detail.query_row([*seq], |r| r.get(0))?;
            let launched = row["launched"].take();
            *row = serde_json::from_str(&data)?;
            row["launched"] = launched;
        }
        drop(detail);
        tx.commit()?;
        Ok(stats)
    }
}

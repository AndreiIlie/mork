use super::{Result, Store};
use mork_core::routing::{WINDOW, observe, report};
use mork_types::quality::QualityAnswer;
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
'build.submitted','brief.approved','lookback.done','route') ORDER BY seq";

impl Store {
    pub fn routing(&self, now: i64) -> Result<Statistics> {
        let tx = self.conn.unchecked_transaction()?;
        let histories = super::quality::histories(&tx, now.saturating_sub(WINDOW), ROWS)?;
        let mut stats = observe::aggregate(now, &histories);
        drop(histories);
        // Only the routes shown by the command need their candidate scores.
        let mut detail = tx.prepare("SELECT data FROM events WHERE seq=?1")?;
        for row in &mut stats.recent {
            let data: String = detail.query_row([row.seq], |r| r.get(0))?;
            let launched = row.data["launched"].take();
            row.data = serde_json::from_str(&data)?;
            row.data["launched"] = launched;
        }
        drop(detail);
        tx.commit()?;
        Ok(stats)
    }

    /// Reads the selected rankings and the existing outcomes for Settings Quality.
    pub fn quality_report(&self, now: i64, project: Option<&str>) -> Result<QualityAnswer> {
        let tx = self.conn.unchecked_transaction()?;
        let mut quality = super::quality::outcomes(&tx, now)?;
        let mut histories = super::quality::histories(&tx, now.saturating_sub(WINDOW), ROWS)?;
        tx.commit()?;
        let routing_projects = report::scope(&mut histories, project, now);
        let stats = observe::aggregate(now, &histories);
        let mut projects = Vec::new();
        let historical = quality
            .builders
            .iter()
            .map(|row| &row.group.project)
            .chain(quality.findings.iter().map(|row| &row.group.project))
            .chain(quality.spend.iter().map(|row| &row.group.project))
            .chain(quality.tools.iter().map(|row| &row.group.project));
        for name in historical.chain(routing_projects.iter()) {
            if !projects.contains(name) {
                projects.push(name.clone());
            }
        }
        if let Some(project) = project {
            quality.builders.retain(|row| row.group.project == project);
            quality.findings.retain(|row| row.group.project == project);
            quality.spend.retain(|row| row.group.project == project);
            quality.tools.retain(|row| row.group.project == project);
        }
        Ok(QualityAnswer { quality, leaderboard: report::leaderboard(&stats, project), projects })
    }
}

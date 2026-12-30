use mork_core::state::{Change, State};
use std::collections::BTreeSet;

use mork_types::attachments::Attachments;
use mork_types::{CardId, ProjectId};
use rusqlite::{Transaction, params};

use super::{Result, Store, put_entity};

pub fn load(s: &mut State, data: &str) -> Result<()> {
    s.apply(&Change::PutAttachments(serde_json::from_str(data)?));
    Ok(())
}

pub fn write(tx: &Transaction<'_>, a: &Attachments) -> Result<()> {
    put_entity(tx, "attachments", &format!("{}/{}", a.project, a.card), &serde_json::to_string(a)?)
}

impl Store {
    /// The cards of ours that hold or held a project's PR, ended ones included.
    pub fn cards_of_pr(&self, project: &ProjectId, pr: u64) -> Result<BTreeSet<CardId>> {
        let sql = "SELECT id FROM entities WHERE kind = 'card' AND json_extract(data, '$.pr') = ?1 \
                   AND json_extract(data, '$.project') = ?2 AND json_extract(data, '$.mode') <> 'review'";
        let mut stmt = self.conn.prepare(sql)?;
        let ids = stmt.query_map(params![pr.cast_signed(), project.as_str()], |r| r.get::<_, String>(0))?;
        Ok(ids.map(|id| id.map(CardId::new)).collect::<rusqlite::Result<_>>()?)
    }
}

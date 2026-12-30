use mork_core::state::{Change, State};
use mork_types::attachments::Attachments;
use rusqlite::Transaction;

use super::{Result, put_entity};

pub fn load(s: &mut State, data: &str) -> Result<()> {
    s.apply(&Change::PutAttachments(serde_json::from_str(data)?));
    Ok(())
}

pub fn write(tx: &Transaction<'_>, a: &Attachments) -> Result<()> {
    put_entity(tx, "attachments", a.card.as_str(), &serde_json::to_string(a)?)
}

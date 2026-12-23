use mork_core::state::{Change, State};
use mork_types::sandbox::Sandbox;
use rusqlite::Transaction;

use super::{Result, drop_entity, put_entity};

pub(super) fn load(s: &mut State, data: &str) -> Result<()> {
    let sandbox: Sandbox = serde_json::from_str(data)?;
    s.sandboxes.insert(sandbox.card.clone(), sandbox);
    Ok(())
}

pub(super) fn write(tx: &Transaction<'_>, c: &Change) -> Result<()> {
    match c {
        Change::PutSandbox(b) => put_entity(tx, "sandbox", b.card.as_str(), &serde_json::to_string(b)?),
        Change::RemoveSandbox { card } => drop_entity(tx, "sandbox", card.as_str()),
        _ => Ok(()),
    }
}

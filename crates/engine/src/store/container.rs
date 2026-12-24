use mork_core::state::{Change, State};
use mork_types::container::Container;
use rusqlite::Transaction;

use super::{Result, drop_entity, put_entity};

const KIND: &str = "container";

pub(super) fn load(s: &mut State, data: &str) -> Result<()> {
    let c: Container = serde_json::from_str(data)?;
    s.containers.insert(c.name.clone(), c);
    Ok(())
}

pub(super) fn write(tx: &Transaction<'_>, c: &Change) -> Result<()> {
    match c {
        Change::PutContainer(b) => put_entity(tx, KIND, &b.name, &serde_json::to_string(b)?),
        Change::RemoveContainer { name } => drop_entity(tx, KIND, name),
        _ => Ok(()),
    }
}

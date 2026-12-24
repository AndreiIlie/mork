use mork_core::state::{Change, State};
use mork_types::container::Container;
use rusqlite::Transaction;

use super::sandbox::OUTCOME;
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
        Change::RemoveContainer { name } => {
            // Its outcomes go with it: no other container has its random name.
            let sql = "DELETE FROM entities WHERE kind = ?1 AND substr(id, 1, instr(id, '/') - 1) = ?2";
            tx.execute(sql, [OUTCOME, name])?;
            drop_entity(tx, KIND, name)
        }
        _ => Ok(()),
    }
}

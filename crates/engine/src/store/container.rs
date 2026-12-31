use mork_core::state::{Change, State};
use mork_types::container::Container;
use mork_types::relay::Outcome;
use rusqlite::{OptionalExtension, Transaction};

use super::{Result, Store, drop_entity, put_entity};

const OUTCOME: &str = "relay-outcome";

impl Store {
    pub(crate) fn relay_outcome(&self, id: &str) -> Result<Option<Outcome>> {
        let sql = "SELECT data FROM entities WHERE kind = ?1 AND id = ?2";
        let data: Option<String> = self.conn.query_row(sql, [OUTCOME, id], |r| r.get(0)).optional()?;
        Ok(data.map(|d| serde_json::from_str(&d)).transpose()?)
    }
}

const KIND: &str = "container";

pub(super) fn load(s: &mut State, data: &str) -> Result<()> {
    let c: Container = serde_json::from_str(data)?;
    s.containers.insert(c.name.clone(), c);
    Ok(())
}

pub(super) fn write(tx: &Transaction<'_>, c: &Change) -> Result<()> {
    match c {
        Change::PutRelayOutcome(o) => put_entity(tx, OUTCOME, &o.id, &serde_json::to_string(o)?),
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

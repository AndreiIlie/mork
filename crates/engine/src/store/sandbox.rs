use mork_core::state::{Change, State};
use mork_types::relay::Outcome;
use mork_types::sandbox::Sandbox;
use rusqlite::{OptionalExtension, Transaction};

use super::{Result, Store, drop_entity, put_entity};

pub(super) const OUTCOME: &str = "relay-outcome";

impl Store {
    fn entity<T: serde::de::DeserializeOwned>(&self, kind: &str, id: &str) -> Result<Option<T>> {
        let sql = "SELECT data FROM entities WHERE kind = ?1 AND id = ?2";
        let data: Option<String> = self.conn.query_row(sql, [kind, id], |r| r.get(0)).optional()?;
        Ok(data.map(|d| serde_json::from_str(&d)).transpose()?)
    }

    /// The saved outcome of a relayed request, by its `<sandbox or container name>/<request ID>`.
    pub(crate) fn relay_outcome(&self, id: &str) -> Result<Option<Outcome>> {
        self.entity(OUTCOME, id)
    }

    /// A card's sandbox as last committed, for its jobs, whose files must not hold its key.
    pub(crate) fn sandbox(&self, card: &str) -> Result<Option<Sandbox>> {
        self.entity("sandbox", card)
    }
}

pub(super) fn load(s: &mut State, data: &str) -> Result<()> {
    let sandbox: Sandbox = serde_json::from_str(data)?;
    s.sandboxes.insert(sandbox.card.clone(), sandbox);
    Ok(())
}

pub(super) fn write(tx: &Transaction<'_>, c: &Change) -> Result<()> {
    match c {
        Change::PutSandbox(b) => put_entity(tx, "sandbox", b.card.as_str(), &serde_json::to_string(b)?),
        Change::PutRelayOutcome(o) => put_entity(tx, OUTCOME, &o.id, &serde_json::to_string(o)?),
        Change::RemoveSandbox { card } => {
            // Its outcomes go with it: no other sandbox has its random name.
            let sql = "DELETE FROM entities WHERE kind = ?1 AND substr(id, 1, instr(id, '/') - 1) = \
                       (SELECT json_extract(data, '$.vm.name') FROM entities WHERE kind = 'sandbox' AND id = ?2)";
            tx.execute(sql, [OUTCOME, card.as_str()])?;
            drop_entity(tx, "sandbox", card.as_str())
        }
        _ => Ok(()),
    }
}

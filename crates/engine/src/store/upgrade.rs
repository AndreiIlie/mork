// Bringing an older state to the newest version, inside the transaction that opens it.

use rusqlite::{Connection, Transaction};

use super::{Result, StoreError, drain, inline_asks, retired, schema, set_meta_in, verification};

// The version of a state this build may open, 0 for an empty file. Read before any pragma or row is written, so a
// refused state stays as its own build left it.
pub(super) fn admitted(conn: &Connection) -> Result<u32> {
    let version: u32 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
    // At version 0, a state older than any version is told from an empty file by its tables.
    let supported = match version {
        0 => conn.query_row("SELECT count(*) FROM sqlite_master", [], |r| r.get::<_, i64>(0))? == 0,
        v => (schema::OLDEST..=schema::NEWEST).contains(&v),
    };
    if !supported {
        return Err(StoreError::Version { found: version, oldest: schema::OLDEST, newest: schema::NEWEST });
    }
    let what = drain::blocking(conn, version)?;
    if what.is_empty() { Ok(version) } else { Err(StoreError::Live { found: version, what }) }
}

pub(super) fn run(tx: &Transaction<'_>, version: u32, build: &str) -> Result<()> {
    if version >= schema::NEWEST {
        return Ok(());
    }
    if version == 0 {
        schema::create(tx)?;
        set_meta_in(tx, "created_by", build)?;
    } else {
        convert(tx, version)?;
    }
    set_meta_in(tx, "migrated_by", build)?;
    tx.pragma_update(None, "user_version", schema::NEWEST)?;
    Ok(())
}

fn convert(tx: &Transaction<'_>, version: u32) -> Result<()> {
    if version < 56 {
        inline_asks::migrate(tx)?;
    }
    if version < retired::SEATS_GONE {
        retired::drop_old_seats(tx)?;
    }
    if version < retired::BASELINE_GONE {
        retired::drop_baselines(tx)?;
    }
    if version < retired::PLAT_GONE {
        retired::drop_plat(tx)?;
    }
    if version < retired::WALL_TESTS_GONE {
        retired::drop_wall_tests(tx)?;
    }
    if version < schema::HOST_GONE {
        retired::drop_host_work(tx)?;
    }
    if version < retired::DREAM_GONE {
        retired::drop_dreams(tx)?;
    }
    if version < schema::ROOMS {
        schema::create_rooms(tx)?;
    }
    if version < schema::VERIFIED_APART {
        verification::migrate(tx, crate::clock::now_ms())?;
    }
    Ok(())
}

//! A sign-in to a Claude pool works in a folder that no container mounts. Claude takes settings from its configuration folder,
//! programs to run among them, and a seat can write in its pool's.

use std::fs::File;
use std::io;
use std::path::PathBuf;

use crate::files::Scratch;
use crate::login_files::{self, CLAUDE_CONFIG, CLAUDE_CREDENTIALS, Destination};
use crate::{claude_accounts, paths::Home, seat_homes};

/// The folder of a sign-in to the pool.
pub fn dir(home: &Home, pool: &str) -> PathBuf {
    home.login_runs().join(login_files::claude_dir(pool))
}

/// A sign-in to a Claude pool, holding the pool's lock until its folder is gone.
pub struct SignIn {
    logins: PathBuf,
    runs: PathBuf,
    pool: String,
    _folder: Scratch,
    _lock: File,
}

impl SignIn {
    /// Waits for a renewal of the pool's login that is under way.
    pub fn begin(home: &Home, pool: &str) -> io::Result<Self> {
        let lock = login_files::hold_claude(home, pool)?;
        let (logins, rel) = (home.logins(), login_files::claude_dir(pool));
        seat_homes::mkdir(&logins, &rel)?;
        for file in [CLAUDE_CREDENTIALS, CLAUDE_CONFIG] {
            login_files::replaceable(&logins, &rel.join(file))?;
        }
        let folder = Scratch::make(dir(home, pool))?;
        Ok(Self { logins, runs: home.login_runs(), pool: pool.to_owned(), _folder: folder, _lock: lock })
    }

    /// Publishes the login a successful run left; `true` when the pool now holds it. Otherwise the pool is as it was.
    pub fn finish(self, succeeded: bool) -> io::Result<bool> {
        if !succeeded || claude_accounts::signed_in(&self.runs, &self.pool).is_none() {
            return Ok(false);
        }
        let (credentials_to, credentials) = self.file(CLAUDE_CREDENTIALS)?;
        let (config_to, config) = self.file(CLAUDE_CONFIG)?;
        let credentials = credentials_to.stage(&credentials, None)?;
        let config = config_to.stage(&config, None)?;
        // INVARIANT: the earlier account goes before the new credentials come, and the new one comes after them.
        // `claude_accounts::signed_in` relies on it.
        mork_sys::remove_beneath(&self.logins, &login_files::claude_dir(&self.pool).join(CLAUDE_CONFIG))?;
        credentials.commit()?;
        config.commit()?;
        Ok(true)
    }

    // Where the pool's file goes, and what the sign-in left for it.
    fn file(&self, name: &str) -> io::Result<(Destination, Vec<u8>)> {
        let rel = login_files::claude_dir(&self.pool).join(name);
        Ok((Destination::new(&self.logins, &rel)?, login_files::read(&self.runs, &rel)?))
    }
}

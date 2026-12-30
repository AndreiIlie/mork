// agy's login for container turns. An agy there reads its access once and stops when that ends, so the login is renewed
// before a turn and never for one that runs; a turn that its access cut short goes on in the next.

use mork_core::agents::expiry::{self, Expired};
use mork_core::decide::Event;
use mork_types::AgentKey;
use mork_types::config::Cli;
use mork_types::state::{Job, LoginAccount, SameAccount};

use super::Engine;
use super::login_renewal::{AGAIN_EARLY, TRIES};
use crate::cli::StreamState;
use crate::clock;
use crate::container_login::{Handed, Login, Pool};
use crate::jobs::folder::JobDir;
use crate::jobs::mini::Folder;

/// A turn with less than this left has the login renewed first.
pub(super) const LEAD_MS: i64 = 30 * 60_000;
// agy asks its model nothing more once five minutes are left. No turn starts on less than one minute above that.
pub(super) const DUE_MS: i64 = 6 * 60_000;
// A turn that goes on after an expiry needs more, or it could be cut short at once again.
const GO_ON_MS: i64 = 10 * 60_000;
// agy's five minutes, and what it takes to say so and end.
const STOPS_MS: i64 = 310_000;

impl Engine {
    /// Whether the seat's next turn has access to start on, of the account that the turn it goes on with had.
    pub(super) fn agy_ready(&mut self, key: &AgentKey) -> bool {
        let logins = self.opts.home.logins();
        let Some(login) = Login::of(&logins, &Pool::Agy) else {
            return self.hold_login(key, crate::container_login::agy_unusable(&logins));
        };
        let going = self.state.agents.get(key).and_then(expiry::goes_on).map(|(_, account)| account.cloned());
        let left = login.ends_ms.map(|at| at - clock::now_ms());
        let least = if going.is_some() { GO_ON_MS } else { DUE_MS };
        let enough = left.is_some_and(|ms| ms >= least);
        if left.is_none_or(|ms| ms < LEAD_MS) {
            let (failed, just) = self.agy_tries();
            if !enough && failed >= TRIES {
                let what = if left.is_none() { "doesn't say when its access ends" } else { "is ending" };
                let reason = format!(
                    "the login of agy {what} and couldn't be renewed on this host. Check that `agy` runs there and \
                     reaches its provider, or run `{}`",
                    Pool::Agy.sign_in()
                );
                return self.hold_login(key, reason);
            }
            if !enough || !just {
                self.renew(&Pool::Agy);
                return false;
            }
        }
        match going.flatten().map(|account| login.agy_account().same(&account)) {
            None | Some(SameAccount::Yes) => true,
            Some(SameAccount::No) => self.hold_login(key, another()),
            Some(SameAccount::Unconfirmed) => self.hold_login(key, unconfirmed()),
        }
    }

    // How often its renewal failed in a row, and whether it did so just now.
    fn agy_tries(&self) -> (u32, bool) {
        let tries = self.links.logins.tries.get(&Pool::Agy);
        tries.map_or((0, false), |t| (t.failed, clock::elapsed(t.last) < AGAIN_EARLY))
    }

    fn hold_login(&mut self, key: &AgentKey, reason: String) -> bool {
        self.apply(&Event::LoginHeld { agent: key.clone(), reason });
        false
    }

    /// What ended a container's turn, when its agy said that its access had and the time it was handed for shows it.
    pub(super) fn expired(&self, job: &Job, dir: &JobDir, stream: &StreamState) -> Option<Expired> {
        let container = job.spec.container.as_ref().filter(|_| stream.expired)?;
        // Without a conversation there is nothing to go on with.
        stream.thread.as_ref().filter(|_| stream.session_started)?;
        let login = Folder::of(&self.opts.home, &container.name).ok()?.login();
        let handed = Handed::read(&login, Cli::Agy).filter(|h| h.mork.job == job.id.as_str())?;
        let ended = dir.exit().ok().flatten().map_or_else(clock::now_ms, |e| e.ended_ms);
        let account = LoginAccount { line: handed.mork.account.clone(), email: handed.mork.email.clone() };
        let done = handed.agy_ends_ms().is_some_and(|at| at - ended <= STOPS_MS);
        done.then_some(Expired { account, progressed: stream.progressed })
    }
}

fn another() -> String {
    format!(
        "agy is signed in to another account on this host now. Run `{}` to sign in to the one it began on",
        Pool::Agy.sign_in()
    )
}

fn unconfirmed() -> String {
    format!(
        "agy's login on this host changed meanwhile, and Mork can't tell whether it is still the same account. Check \
         it, and run `{}` if it is the wrong one",
        Pool::Agy.sign_in()
    )
}

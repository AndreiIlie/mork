// Codex's usage limits (1.4.8, Codex 7), agy's while its token exists (fac-657), and Vibe's Pro/PAYG billing check
// (fac-992): each CLI's read on the host in the login home, one at a time, cut at 20 s, on a thread of its own.

use std::io;
use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::Duration;

use mork_core::decide::Event;
use mork_types::config::Cli;
use mork_types::usage::{VibeAuth, VibePoolStatus};

use super::{Engine, Phase};
use crate::container_login::{Login, Pool};
use crate::jobs::maintenance::{Cancel, Op, Run};
use crate::jobs::renewal;
use crate::login_files::Stamp;
use crate::paths::Home;
use crate::vibe_billing::{self, BillingOutcome};
use crate::{agy_login, cli, clock, codex_login, login_files, random, vibe_login};

/// The exchange, as F-X5 records it.
pub const LINES: [&str; 3] = [
    r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"clientInfo":{"name":"mork","title":"mork usage","version":"1"},"capabilities":{"experimentalApi":false}}}"#,
    r#"{"jsonrpc":"2.0","method":"initialized"}"#,
    r#"{"jsonrpc":"2.0","id":2,"method":"account/rateLimits/read"}"#,
];

/// A read is cut after this long, in real time (1.10.6).
pub const CUT: Duration = Duration::from_secs(20);
/// Reads are a minute apart, on the engine's clock.
pub const EVERY_MS: i64 = 60_000;

#[derive(Debug)]
struct Read {
    answer: io::Result<String>,
    // The login it was made with; an error when Mork can't tell that the shared one is still that login.
    of: io::Result<Of>,
}

// A shared login file as a read found or left it, and Codex's account in it.
#[derive(Debug)]
struct Of {
    stamp: Option<Stamp>,
    account: Option<String>,
}

// What the billing check said, and the shared login it is about.
type VibeRead = (BillingOutcome, Option<Stamp>);

#[derive(Debug)]
struct Slot<T> {
    running: Option<Receiver<T>>,
    last_ms: Option<i64>,
    cancel: Arc<Cancel>,
}

impl<T> Default for Slot<T> {
    fn default() -> Self {
        Self { running: None, last_ms: None, cancel: Arc::default() }
    }
}

impl<T: Send + 'static> Slot<T> {
    // Has `read` run on a thread of its own, under a cancel of its own.
    fn start(&mut self, read: impl FnOnce(&Cancel) -> T + Send + 'static) {
        let (tx, rx) = std::sync::mpsc::channel();
        self.cancel = Arc::default();
        let cancel = Arc::clone(&self.cancel);
        std::thread::spawn(move || {
            let _ = tx.send(read(&cancel));
        });
        self.running = Some(rx);
    }
}

// A read's copy of its login, under the login's lock.
enum Held {
    Codex(login_files::Trusted),
    Agy(agy_login::Trusted, Home),
}

#[derive(Debug, Default)]
pub struct Reader {
    codex: Slot<Read>,
    // Whether a read of Codex's has ended since Mork started.
    codex_ended: bool,
    agy: Slot<Read>,
    vibe: Slot<VibeRead>,
}

impl Reader {
    fn slot(&mut self, cli: Cli) -> &mut Slot<Read> {
        if cli == Cli::Agy { &mut self.agy } else { &mut self.codex }
    }

    pub(super) fn reset_vibe_timer(&mut self) {
        self.vibe.last_ms = None;
    }

    pub(super) fn codex_running(&self) -> bool {
        self.codex.running.is_some()
    }

    /// Whether the first read of Codex's since Mork started, which tells a refused login, is still to end.
    pub(super) fn codex_first_due(&self) -> bool {
        !self.codex_ended && (self.codex.last_ms.is_none() || self.codex_running())
    }

    pub(super) fn vibe_running(&self) -> bool {
        self.vibe.running.is_some()
    }
}

impl Engine {
    /// Takes each finished read's answer; starts the next of each when one is due.
    pub(super) fn read_limits(&mut self) {
        for cli in [Cli::Codex, Cli::Agy] {
            self.read_limits_of(cli);
        }
        self.read_vibe_limits();
    }

    fn read_limits_of(&mut self, cli: Cli) {
        // A Codex that ignored the closed address would spend the same refresh token.
        let renewing = cli == Cli::Codex && self.renewing_codex();
        let slot = self.limits_read.slot(cli);
        if let Some(rx) = &slot.running {
            let answered = match rx.try_recv() {
                Ok(result) => Some(result),
                Err(TryRecvError::Disconnected) => None,
                Err(TryRecvError::Empty) => return,
            };
            slot.running = None;
            self.limits_read.codex_ended |= cli == Cli::Codex;
            if let Some(read) = answered {
                self.read_ended(cli, read);
            }
            return;
        }
        let now = clock::now_ms();
        if slot.last_ms.is_some_and(|t| now - t < EVERY_MS) || !matches!(self.phase, Phase::Ready) || renewing {
            return;
        }
        slot.last_ms = Some(now);
        // agy reads only for a sign-in: no token, no read.
        if cli == Cli::Agy && !self.agy_signed_in() {
            return;
        }
        // Each reads on a copy of its own; a sign-in to agy holding the lock has this minute skipped.
        let home = &self.opts.home;
        let (held, op) = match cli {
            Cli::Agy => (
                agy_login::Trusted::try_begin(home).map(|run| run.map(|run| Held::Agy(run, home.clone()))),
                Op::ReadAgy,
            ),
            _ => (codex_login::try_read(home).map(|run| run.map(Held::Codex)), Op::ReadCodex),
        };
        let held = match held {
            Ok(Some(held)) => held,
            Ok(None) => return,
            Err(e) => return self.log(&format!("{} limits: {e}", cli.as_str())),
        };
        let run = Run::new(&self.ctx, op);
        self.limits_read.slot(cli).start(move |cancel| held.read(&run, cancel));
    }

    // Takes a read's answer, unless the login has become another account's meanwhile.
    fn read_ended(&mut self, cli: Cli, Read { answer, of }: Read) {
        let refused = answer.as_ref().is_ok_and(|text| login_refused(text));
        let changed = || io::Error::other("its login changed during the read");
        let had = match of.and_then(|of| if self.still(cli, &of) { Ok(of.stamp) } else { Err(changed()) }) {
            Ok(had) => {
                self.limits_answered(cli, answer);
                had
            }
            Err(e) => {
                self.log(&format!("{} limits: the reading was left out: {e}", cli.as_str()));
                None
            }
        };
        if cli == Cli::Codex {
            self.codex_read(had.filter(|_| refused));
        }
    }

    // Whether the shared login is still the one a read was made with. A host turn's renewal keeps Codex's account.
    fn still(&self, cli: Cli, of: &Of) -> bool {
        let logins = self.opts.home.logins();
        let file = if cli == Cli::Agy { login_files::AGY } else { login_files::CODEX };
        login_files::stamp(&logins, Path::new(file)) == of.stamp
            || of.account.is_some() && Login::of(&logins, &Pool::Codex).map(|l| l.account) == of.account
    }

    fn read_vibe_limits(&mut self) {
        if let Some(rx) = &self.limits_read.vibe.running {
            let answered = match rx.try_recv() {
                Ok(result) => Some(result),
                Err(TryRecvError::Disconnected) => None,
                Err(TryRecvError::Empty) => return,
            };
            self.limits_read.vibe.running = None;
            if let Some((outcome, of)) = answered {
                self.vibe_limits_answered(outcome, of);
            }
            return;
        }
        let now = clock::now_ms();
        if self.limits_read.vibe.last_ms.is_some_and(|t| now - t < EVERY_MS) || !matches!(self.phase, Phase::Ready) {
            return;
        }
        if !self.vibe_signed_in() {
            return;
        }
        self.limits_read.vibe.last_ms = Some(now);
        let Some(trusted) = (match vibe_login::Trusted::try_begin(&self.opts.home) {
            Ok(trusted) => trusted,
            Err(e) => return self.log(&format!("vibe limits: {e}")),
        }) else {
            return;
        };
        let session_id = match random::uuid() {
            Ok(id) => id,
            Err(e) => return self.log(&format!("vibe limits: {e}")),
        };
        let run = Run::new(&self.ctx, Op::ReadVibe);
        self.limits_read.vibe.start(move |cancel| run_vibe_poll(&run, &session_id, now, trusted, cancel));
    }

    fn vibe_limits_answered(&mut self, outcome: BillingOutcome, of: Option<Stamp>) {
        let failed = |auth, stamp, detail| VibePoolStatus { auth, identity: None, stamp, detail, budget: None };
        let Some(now) = login_files::stamp(&self.opts.home.logins(), Path::new(login_files::VIBE)) else {
            return self.set_vibe_status(failed(VibeAuth::Missing, None, Some("run `mork login vibe`".into())));
        };
        let stamp = vibe_login::fingerprint(now);
        // A failure of the login before this one says nothing of this one either.
        if of != Some(now) {
            let detail = Some("Vibe login changed; awaiting billing check".into());
            self.set_vibe_status(failed(VibeAuth::IdentityChanged, Some(stamp), detail));
            self.limits_read.reset_vibe_timer();
            return;
        }
        match outcome {
            BillingOutcome::Ready { identity, window, budget } => {
                self.views_cache.vibe_status = VibePoolStatus::ready_with(identity, stamp, budget);
                let limits = super::limits_of(Cli::Vibe, &[*window], clock::now_ms());
                self.apply(&Event::LimitsSeen { limits, at: None, whole: Some(Cli::Vibe) });
                self.publish_screen();
            }
            BillingOutcome::Failed { auth, detail } => {
                self.log(&format!("vibe limits: {detail}"));
                self.set_vibe_status(failed(auth, Some(stamp), Some(detail)));
                if auth == VibeAuth::IdentityChanged {
                    self.limits_read.reset_vibe_timer();
                }
            }
        }
    }

    fn set_vibe_status(&mut self, status: VibePoolStatus) {
        if self.views_cache.vibe_status != status {
            self.views_cache.vibe_status = status;
            self.publish_screen();
        }
    }

    /// A clean shutdown ends the reads in flight: no process of them is left (T1.24).
    pub(super) fn end_limits_read(&mut self) {
        self.limits_read.codex.cancel.end();
        self.limits_read.agy.cancel.end();
        self.limits_read.vibe.cancel.end();
    }

    // A seat can replace the token, so check its type through the logins root.
    fn agy_signed_in(&self) -> bool {
        crate::login_files::regular(&self.opts.home.logins(), Path::new(crate::login_files::AGY)).is_ok()
    }

    fn vibe_signed_in(&self) -> bool {
        crate::login_files::regular(&self.opts.home.logins(), Path::new(crate::login_files::VIBE)).is_ok()
    }

    fn limits_answered(&mut self, cli: Cli, result: io::Result<String>) {
        let read = if cli == Cli::Agy { cli::limits::agy_read } else { cli::limits::codex_read };
        match result.map_err(|e| e.to_string()).and_then(|text| read(&text)) {
            Ok(windows) => {
                let limits = super::limits_of(cli, &windows, clock::now_ms());
                self.apply(&Event::LimitsSeen { limits, at: None, whole: Some(cli) });
            }
            Err(e) => self.log(&format!("{} limits: {e}", cli.as_str())),
        }
    }
}

impl Held {
    fn read(self, run: &Run, cancel: &Cancel) -> Read {
        match self {
            Self::Codex(copy) => {
                let account = copy.seed().and_then(Login::codex).map(|l| l.account);
                let of = Ok(Of { stamp: copy.stamp(), account });
                Read { answer: run.read(&LINES, CUT, cancel), of }
            }
            Self::Agy(copy, home) => {
                let answer = run.read(&[], CUT, cancel);
                let settled =
                    copy.renewed(&home, answer.as_ref().is_ok_and(|text| cli::limits::agy_read(text).is_ok()));
                let replaced = || io::Error::other("its login changed during the read");
                let of = settled.and_then(|s| s.stamp.ok_or_else(replaced));
                Read { answer, of: of.map(|stamp| Of { stamp: Some(stamp), account: None }) }
            }
        }
    }
}

// Whether Codex's provider refused the access that a read used.
fn login_refused(text: &str) -> bool {
    text.lines().filter_map(|l| serde_json::from_str(l).ok()).any(|said| renewal::refused(&said))
}

fn run_vibe_poll(
    run: &Run,
    session_id: &str,
    started_ms: i64,
    trusted: vibe_login::Trusted,
    cancel: &Cancel,
) -> VibeRead {
    let had = trusted.stamp();
    let fail = |auth, detail: String| (BillingOutcome::Failed { auth, detail }, had);
    let raw = match run.exchange(cancel, |stdin, rx, _| {
        let mut stdin = stdin.ok_or_else(|| io::Error::other("missing vibe-app-server stdin"))?;
        cli::vibe::account_exchange(&mut stdin, rx, session_id, run.cwd(), CUT)
    }) {
        Ok(val) => val,
        Err(e) => return fail(VibeAuth::Unavailable, e.to_string()),
    };
    let account = match vibe_billing::parse_account_read(&raw) {
        Ok(acc) => acc,
        Err((auth, detail)) => return fail(auth, detail),
    };
    let copy = match trusted.read_copy() {
        Ok(Some(bytes)) => bytes,
        Ok(None) => return fail(VibeAuth::Missing, "Vibe login copy disappeared during account/read".into()),
        Err(e) => return fail(VibeAuth::Unavailable, e.to_string()),
    };
    let Some(bundle) = vibe_login::parse_bundle(&copy) else {
        return fail(VibeAuth::Unavailable, "Vibe OIDC token store is unusable after account/read".into());
    };
    let identity = match vibe_billing::check_identity(&bundle, &account) {
        Ok(id) => id,
        Err((auth, detail)) => return fail(auth, detail),
    };
    // Publish a valid OIDC token refresh immediately so transient billing errors never drop a rotated refresh token.
    let left = match trusted.settle(true) {
        Ok(left) if left.holds => left.stamp,
        Ok(_) => return fail(VibeAuth::IdentityChanged, "Vibe login changed during billing check".into()),
        Err(e) => return fail(VibeAuth::Unavailable, format!("Vibe refreshed login was not published: {e}")),
    };
    // Stamp the reading with `started_ms` so an in-flight poll can never out-date a newer quota rejection.
    (vibe_billing::fetch(&bundle, &account, &identity, started_ms), left)
}

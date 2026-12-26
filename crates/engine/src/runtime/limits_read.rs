// Codex's usage limits (1.4.8, Codex 7), agy's while its token exists (fac-657), and Vibe's Pro/PAYG billing check
// (fac-992): each CLI's read walled with the login home, one at a time, cut at 20 s, on a thread of its own.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::AtomicI32;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::Duration;

use mork_core::decide::Event;
use mork_types::AgentKey;
use mork_types::config::Cli;
use mork_types::job::JobSpec;
use mork_types::usage::{VibeAuth, VibePoolStatus};

use super::{Engine, Phase};
use crate::agy_login::Trusted;
use crate::jobs::launch::{self, Answer};
use crate::jobs::renewal;
use crate::login_files::Stamp;
use crate::vibe_billing::{self, BillingOutcome};
use crate::{cli, clock, login_files, random, vibe_login};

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
    answer: std::io::Result<String>,
    // What publishing agy's renewed login said.
    published: std::io::Result<()>,
    // Codex's login file as it was before the read.
    had: Option<Stamp>,
}

type VibeRead = (BillingOutcome, Option<String>);

#[derive(Debug)]
struct Slot<T> {
    running: Option<Receiver<T>>,
    last_ms: Option<i64>,
    group: Arc<AtomicI32>,
}

impl<T> Default for Slot<T> {
    fn default() -> Self {
        Self { running: None, last_ms: None, group: Arc::default() }
    }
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
            if let Some(Read { answer, published, had }) = answered {
                if let Err(e) = published {
                    self.log(&format!("agy limits: its renewed login was not published: {e}"));
                }
                let refused = answer.as_ref().is_ok_and(|text| login_refused(text));
                self.limits_answered(cli, answer);
                if cli == Cli::Codex {
                    self.codex_read(had.filter(|_| refused));
                }
            }
            return;
        }
        let now = clock::now_ms();
        if slot.last_ms.is_some_and(|t| now - t < EVERY_MS)
            || !matches!(self.phase, Phase::Ready)
            || super::super::jobs::context::wall_unavailable().is_some()
            || renewing
        {
            return;
        }
        slot.last_ms = Some(now);
        // agy runs walled alone, and reads only for a sign-in: no token, no read.
        if cli == Cli::Agy && !self.agy_signed_in() {
            return;
        }
        // The agy read renews the login in a copy of its own; a sign-in holding the lock has this minute skipped.
        let trusted = match (cli == Cli::Agy).then(|| Trusted::try_begin(&self.opts.home)).transpose() {
            Ok(Some(None)) => return,
            Ok(trusted) => trusted.flatten(),
            Err(e) => return self.log(&format!("agy limits: {e}")),
        };
        let spec = match self.limits_spec(cli, now) {
            Ok(spec) => spec,
            Err(e) => return self.log(&format!("{} limits: {e}", cli.as_str())),
        };
        let root = self.opts.home.root().to_path_buf();
        let (tx, rx) = std::sync::mpsc::channel();
        let group = Arc::clone(&self.limits_read.slot(cli).group);
        let had = login_files::stamp(&self.opts.home.logins(), Path::new(login_files::CODEX));
        std::thread::spawn(move || {
            let how = if cli == Cli::Agy { Answer::AtExit } else { Answer::Rpc(&LINES) };
            let answer = launch::walled_read(&spec, &root, how, CUT, &group);
            let parsed = answer.as_ref().is_ok_and(|text| cli::limits::agy_read(text).is_ok());
            let published = trusted.map_or(Ok(()), |run| run.finish(parsed).map(drop));
            let _ = tx.send(Read { answer, published, had });
        });
        self.limits_read.slot(cli).running = Some(rx);
    }

    fn read_vibe_limits(&mut self) {
        if let Some(rx) = &self.limits_read.vibe.running {
            let answered = match rx.try_recv() {
                Ok(result) => Some(result),
                Err(TryRecvError::Disconnected) => None,
                Err(TryRecvError::Empty) => return,
            };
            self.limits_read.vibe.running = None;
            if let Some((outcome, post_stamp)) = answered {
                self.vibe_limits_answered(outcome, post_stamp);
            }
            return;
        }
        let now = clock::now_ms();
        if self.limits_read.vibe.last_ms.is_some_and(|t| now - t < EVERY_MS)
            || !matches!(self.phase, Phase::Ready)
            || super::super::jobs::context::wall_unavailable().is_some()
        {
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
        let (spec, session_id) = match (self.limits_spec(Cli::Vibe, now), random::uuid()) {
            (Ok(spec), Ok(id)) => (spec, id),
            (Err(e), _) => return self.log(&format!("vibe limits: {e}")),
            (_, Err(e)) => return self.log(&format!("vibe limits: {e}")),
        };
        let (root, logins) = (self.opts.home.root().to_path_buf(), self.opts.home.logins());
        let (tx, rx) = std::sync::mpsc::channel();
        let group = Arc::clone(&self.limits_read.vibe.group);
        std::thread::spawn(move || {
            let res = run_vibe_poll(&spec, &root, &logins, &session_id, now, trusted, &group);
            let _ = tx.send(res);
        });
        self.limits_read.vibe.running = Some(rx);
    }

    fn vibe_limits_answered(&mut self, outcome: BillingOutcome, post_stamp: Option<String>) {
        let current_stamp = vibe_login::shared_stamp(&self.opts.home.logins());
        if current_stamp.is_none() {
            self.set_vibe_status(VibePoolStatus {
                auth: VibeAuth::Missing,
                identity: None,
                stamp: None,
                detail: Some("run `mork login vibe`".into()),
                budget: None,
            });
            return;
        }
        match outcome {
            BillingOutcome::Ready { identity, window, budget } if current_stamp == post_stamp => {
                self.views_cache.vibe_status =
                    VibePoolStatus::ready_with(identity, current_stamp.unwrap_or_default(), budget);
                let limits = super::limits_of(Cli::Vibe, &[*window], clock::now_ms());
                self.apply(&Event::LimitsSeen { limits, at: None, whole: Some(Cli::Vibe) });
                self.publish_screen();
            }
            BillingOutcome::Ready { .. } => {
                self.set_vibe_status(VibePoolStatus {
                    auth: VibeAuth::IdentityChanged,
                    identity: None,
                    stamp: current_stamp,
                    detail: Some("Vibe login changed; awaiting billing check".into()),
                    budget: None,
                });
                self.limits_read.reset_vibe_timer();
            }
            BillingOutcome::Failed { auth, detail } => {
                self.log(&format!("vibe limits: {detail}"));
                self.set_vibe_status(VibePoolStatus {
                    auth,
                    identity: None,
                    stamp: current_stamp,
                    detail: Some(detail),
                    budget: None,
                });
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
        launch::end_group(&self.limits_read.codex.group);
        launch::end_group(&self.limits_read.agy.group);
        launch::end_group(&self.limits_read.vibe.group);
    }

    // A seat can replace the token, so check its type through the logins root.
    fn agy_signed_in(&self) -> bool {
        crate::login_files::regular(&self.opts.home.logins(), Path::new(crate::login_files::AGY)).is_ok()
    }

    fn vibe_signed_in(&self) -> bool {
        crate::login_files::regular(&self.opts.home.logins(), Path::new(crate::login_files::VIBE)).is_ok()
    }

    fn limits_answered(&mut self, cli: Cli, result: std::io::Result<String>) {
        let read = if cli == Cli::Agy { cli::limits::agy_read } else { cli::limits::codex_read };
        match result.map_err(|e| e.to_string()).and_then(|text| read(&text)) {
            Ok(windows) => {
                let limits = super::limits_of(cli, &windows, clock::now_ms());
                self.apply(&Event::LimitsSeen { limits, at: None, whole: Some(cli) });
            }
            Err(e) => self.log(&format!("{} limits: {e}", cli.as_str())),
        }
    }

    // Limits reads need the shared login outside any seat's home.
    fn limits_spec(&self, cli: Cli, now: i64) -> Result<JobSpec, String> {
        let argv: Vec<String> = match cli {
            Cli::Agy => ["agy", "usage", "--json"].map(str::to_owned).to_vec(),
            Cli::Vibe => cli::vibe::argv(),
            _ => cli::codex::app_server(),
        };
        let mut spec = self.host_spec(cli, None, argv, now)?;
        // A stop, a reload or the cut can end the read at any moment, so it must never be renewing the shared login.
        if cli == Cli::Codex {
            spec.env.insert("CODEX_REFRESH_TOKEN_URL_OVERRIDE".into(), cli::codex::RENEWS_AT.into());
        }
        Ok(spec)
    }

    /// The job of a CLI that Mork runs for itself on a shared login, a Claude one's its pool `account`'s.
    pub(super) fn host_spec(
        &self,
        cli: Cli,
        account: Option<&str>,
        argv: Vec<String>,
        now: i64,
    ) -> Result<JobSpec, String> {
        let owner = AgentKey::new(format!("limits/{}", cli.as_str()));
        let id = random::job_id(now, &owner, &self.opts.home.jobs()).map_err(|e| e.to_string())?;
        let home = self.opts.home.login_home();
        let mut env = self.ctx.env(&id, &owner, None, &[], &self.opts.home.job(id.as_str()).join("io"));
        if cli == Cli::Agy {
            env.insert("AGY_CLI_DISABLE_AUTO_UPDATE".into(), "true".into());
        }
        crate::seat_homes::env(&self.opts.home, &home, account, &mut env);
        if cli == Cli::Vibe {
            crate::seat_homes::vibe_env(&mut env);
        }
        let mut places = self.ctx.places(&home, Vec::new(), Vec::new(), None, &[])?;
        crate::seat_homes::login_places(&self.opts.home, &home, cli, account, &mut places)
            .map_err(|e| e.to_string())?;
        Ok(self.ctx.spec(
            &id,
            mork_types::job::JobKind::Turn,
            &owner,
            argv,
            &home.display().to_string(),
            &places,
            env,
            Some(self.ctx.config.mork.ports.clone()),
            now,
        ))
    }
}

// Whether Codex's provider refused the access that a read used.
fn login_refused(text: &str) -> bool {
    text.lines().filter_map(|l| serde_json::from_str(l).ok()).any(|said| renewal::refused(&said))
}

fn run_vibe_poll(
    spec: &JobSpec,
    root: &Path,
    logins: &Path,
    session_id: &str,
    started_ms: i64,
    trusted: vibe_login::Trusted,
    group: &AtomicI32,
) -> VibeRead {
    let fail = |auth, detail: String| (BillingOutcome::Failed { auth, detail }, None);
    let raw = match launch::walled_exchange(spec, root, true, group, |stdin, rx, _| {
        let mut stdin = stdin.ok_or_else(|| std::io::Error::other("missing vibe-app-server stdin"))?;
        cli::vibe::account_exchange(&mut stdin, rx, session_id, &spec.cwd, CUT)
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
    match trusted.finish(true) {
        Ok(true) => {}
        Ok(false) => return fail(VibeAuth::IdentityChanged, "Vibe login changed during billing check".into()),
        Err(e) => return fail(VibeAuth::Unavailable, format!("Vibe refreshed login was not published: {e}")),
    }
    let post_stamp = vibe_login::shared_stamp(logins);
    // Stamp the reading with `started_ms` so an in-flight poll can never out-date a newer quota rejection.
    let outcome = vibe_billing::fetch(&bundle, &account, &identity, started_ms);
    (outcome, post_stamp)
}

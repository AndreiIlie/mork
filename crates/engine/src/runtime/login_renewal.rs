// The logins that container turns run on: renewed on the host by the official CLI shortly before their access ends, and
// each running turn's copy kept in step with its pool while the pool is still signed in to the turn's account.

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant};

use mork_core::decide::Event;
use mork_types::config::Cli;
use mork_types::state::SameAccount;
use mork_types::{AgentKey, JobId};

use super::limits_read::LINES;
use super::{Engine, Phase, agy_renewal};
use crate::agy_login;
use crate::cli;
use crate::clock;
use crate::codex_login;
use crate::container_login::{self, Handed, Login, Pool};
use crate::jobs::folder::JobDir;
use crate::jobs::maintenance::{Op, Run};
use crate::jobs::mini::Folder;
use crate::jobs::renewal;
use crate::login_files::{self, Stamp};
use crate::paths::Home;
use crate::vibe_login;

// Claude renews a login only once less than this is left of its access, and a running Codex reads its file again only
// then. No turn starts on less.
const DUE_MS: i64 = 5 * 60_000;
// Codex has no lock against two renewals at once, so Mork's runs only while no host turn of Codex does: this long
// before the end, there is time to find such a moment.
const CODEX_LEAD_MS: i64 = 30 * 60_000;
const AGAIN: Duration = Duration::from_secs(30);
// While its access still lasts.
pub(super) const AGAIN_EARLY: Duration = Duration::from_secs(5 * 60);
// Failed tries before a seat that waits for the login is held.
pub(super) const TRIES: u32 = 4;
// How long a seat waits for a host turn of Codex to renew the login or end.
const BEHIND: Duration = Duration::from_secs(10 * 60);
// How long a refused turn waits for the renewal that is due.
const REFUSED: Duration = Duration::from_secs(90);
// Past its cut, a renewal has its processes to end and its login to publish.
const ENDING: Duration = Duration::from_secs(6);

#[derive(Debug)]
pub(super) struct Tries {
    pub(super) failed: u32,
    pub(super) last: Instant,
}

// A running turn's copy as this engine last left it.
#[derive(Debug)]
struct Copy {
    job: JobId,
    stamps: Vec<Option<Stamp>>,
    // When its access ends; none once its pool's login is no longer that account's.
    ends_ms: Option<i64>,
}

// A seat's wait behind a host turn of Codex.
#[derive(Debug)]
struct Behind {
    since: Instant,
    // Whether it waited still when the last turns were started.
    seen: bool,
}

#[derive(Debug, Default)]
pub struct Renewals {
    running: Option<(Pool, Receiver<Result<(), String>>)>,
    pub(super) tries: BTreeMap<Pool, Tries>,
    // By container; none once its folder is known to hold no login.
    copies: BTreeMap<String, Option<Copy>>,
    refused: BTreeMap<JobId, Instant>,
    // Codex's login file as it was when its access was refused: nothing else says that it needs renewing.
    codex_refused: Option<Stamp>,
    behind: BTreeMap<AgentKey, Behind>,
}

impl Renewals {
    pub(super) fn clear_copy(&mut self, container: &str) {
        self.copies.insert(container.to_owned(), None);
    }
}

// A container's turn that hasn't settled.
struct Running {
    job: JobId,
    pool: Pool,
    container: String,
}

fn due(ends_ms: Option<i64>) -> bool {
    ends_within(ends_ms, DUE_MS)
}

fn ends_within(ends_ms: Option<i64>, ms: i64) -> bool {
    ends_ms.is_some_and(|at| at - clock::now_ms() < ms)
}

fn lead(pool: &Pool) -> i64 {
    match pool {
        Pool::Claude(_) | Pool::Vibe => DUE_MS,
        Pool::Codex => CODEX_LEAD_MS,
        Pool::Agy => agy_renewal::LEAD_MS,
    }
}

// Whether the pool's login ends within `ms`. Mork must know when agy's and Vibe's do.
fn short(pool: &Pool, login: &Login, ms: i64) -> bool {
    ends_within(login.ends_ms, ms) || matches!(pool, Pool::Agy | Pool::Vibe) && login.ends_ms.is_none()
}

fn cut(pool: &Pool) -> Duration {
    match pool {
        Pool::Claude(_) => renewal::CLAUDE_CUT,
        Pool::Codex => renewal::CODEX_CUT,
        Pool::Agy => renewal::AGY_CUT,
        Pool::Vibe => renewal::VIBE_CUT,
    }
}

impl Engine {
    /// Renews the logins in use that need it, and brings every container's copy in step.
    pub(super) fn logins_tick(&mut self) {
        // Every seat that waited has seen these by now.
        for t in self.links.logins.tries.values_mut().filter(|t| t.failed >= TRIES) {
            t.failed = 0;
        }
        self.links.logins.behind.retain(|_, wait| std::mem::take(&mut wait.seen));
        self.take_renewal();
        let turns = self.container_turns();
        self.keep_copies(&turns);
        let of = |t: &Running| {
            let copy = self.links.logins.copies.get(&t.container)?.as_ref();
            copy.filter(|c| ends_within(c.ends_ms, lead(&t.pool))).map(|_| t.pool.clone())
        };
        let pools: BTreeSet<Pool> = turns.iter().filter_map(of).collect();
        for pool in pools {
            self.renew(&pool);
        }
    }

    fn container_turns(&self) -> Vec<Running> {
        let of = |j: &mork_types::state::Job| {
            let container = j.spec.container.as_ref()?.name.clone();
            let pool = Pool::of(super::watch::cli_of(&self.state, &j.id)?, j.account.as_deref())?;
            Some(Running { job: j.id.clone(), pool, container })
        };
        self.state.jobs.values().filter(|j| j.settled.is_none()).filter_map(of).collect()
    }

    fn keep_copies(&mut self, turns: &[Running]) {
        let mut replaced: BTreeMap<(Pool, bool), Vec<JobId>> = BTreeMap::new();
        for t in turns {
            let stamps = self.login_stamps(&t.pool);
            let known = self.links.logins.copies.get(&t.container).and_then(Option::as_ref);
            if known.is_some_and(|c| c.job == t.job && c.stamps == stamps) {
                continue;
            }
            match self.bring(t) {
                Ok(SameAccount::Yes) => {}
                Ok(same) => {
                    let known = same == SameAccount::No;
                    replaced.entry((t.pool.clone(), known)).or_default().push(t.job.clone());
                }
                Err(e) => self.log(&format!("{}: its login couldn't be handed on: {e}", t.job)),
            }
        }
        for ((pool, confirmed), jobs) in replaced {
            let account = pool.account().map(str::to_owned);
            self.apply(&Event::LoginReplaced { cli: pool.cli(), account, confirmed, jobs });
        }
        let used: BTreeSet<&str> = turns.iter().map(|t| t.container.as_str()).collect();
        self.links.logins.copies.retain(|name, _| self.state.containers.contains_key(name));
        let idle = |n: &&String| !used.contains(n.as_str()) && !matches!(self.links.logins.copies.get(*n), Some(None));
        for name in self.state.containers.keys().filter(idle).cloned().collect::<Vec<_>>() {
            let gone = Folder::of(&self.opts.home, &name).and_then(|f| container_login::take_back(&f.login()));
            match gone {
                Ok(()) => drop(self.links.logins.copies.insert(name, None)),
                Err(e) => self.log(&format!("{name}: its turn's login couldn't be removed: {e}")),
            }
        }
    }

    fn login_stamps(&self, pool: &Pool) -> Vec<Option<Stamp>> {
        pool.files().iter().map(|f| login_files::stamp(&self.opts.home.logins(), f)).collect()
    }

    // Whether the provider refused the access that Codex's login still holds.
    fn known_refused(&self, pool: &Pool) -> bool {
        let refused = self.links.logins.codex_refused.filter(|_| *pool == Pool::Codex);
        refused.is_some() && self.login_stamps(pool) == [refused]
    }

    /// Hands a turn about to start its pool's login.
    pub(super) fn hand_login(&mut self, id: &JobId) -> Result<(), String> {
        let turn = self.container_turns().into_iter().find(|t| t.job == *id);
        let turn = turn.ok_or("the turn has no account to sign in with")?;
        self.bring(&turn).map(drop)
    }

    // Brings a turn's copy in step, unless its pool may be signed in to another account, whose access it never gets.
    fn bring(&mut self, t: &Running) -> Result<SameAccount, String> {
        let words = |e: std::io::Error| e.to_string();
        // Before the login is read, so a change meanwhile is seen on the next tick.
        let copy = Copy { job: t.job.clone(), stamps: self.login_stamps(&t.pool), ends_ms: None };
        self.links.logins.copies.insert(t.container.clone(), Some(copy));
        let login = Login::of(&self.opts.home.logins(), &t.pool);
        let dir = Folder::of(&self.opts.home, &t.container).map_err(words)?.login();
        // After a restart the copy itself says which account its turn began on.
        let kept = Handed::read(&dir, t.pool.cli()).filter(|h| h.mork.job == t.job.as_str());
        if kept.is_none() && t.pool == Pool::Vibe {
            self.billed(login.as_ref().map(|l| l.account.as_str()))?;
        }
        let same = match (&kept, &login) {
            (None, None) => return Err(format!("{} has no usable sign-in on this host", t.pool)),
            (Some(k), Some(l)) => l.still(&t.pool, &k.mork),
            _ => SameAccount::Yes,
        };
        let goes_on = same == SameAccount::Yes;
        // A running agy never reads its login again, and the end of the access it was handed tells why it stopped.
        let stays = |k: &Handed| t.pool == Pool::Agy || login.as_ref().is_some_and(|l| l.is_in(k));
        if let Some(l) = login.as_ref().filter(|_| goes_on && !kept.as_ref().is_some_and(stays)) {
            l.hand(&dir, &t.pool, &l.turn(t.job.to_string(), &t.pool)).map_err(words)?;
        }
        if let Some(Some(copy)) = self.links.logins.copies.get_mut(&t.container) {
            copy.ends_ms = login.filter(|_| goes_on && t.pool != Pool::Agy).and_then(|l| l.ends_ms);
        }
        Ok(same)
    }

    /// Whether a container seat's next turn has a login to start on; one that is ending is renewed first.
    pub(super) fn login_ready(&mut self, key: &AgentKey) -> bool {
        let seat = self.seat_of(key).ok();
        let Some(pool) = seat.and_then(|s| Pool::of(s.cli, s.account.as_deref())) else { return true };
        // Until the CLI has ended it can replace the access once more.
        if self.links.logins.running.as_ref().is_some_and(|(p, _)| *p == pool) {
            return false;
        }
        if pool == Pool::Agy {
            return self.agy_ready(key);
        }
        let sign_in = pool.sign_in();
        let Some(login) = Login::of(&self.opts.home.logins(), &pool) else {
            // A Claude pool is seen to be signed out within a second, and the seat then waits for the sign-in.
            if pool == Pool::Codex {
                let reason = format!("Codex isn't signed in with ChatGPT on this host. Run `{sign_in}`");
                self.apply(&Event::LoginHeld { agent: key.clone(), reason });
            }
            return false;
        };
        let refused = self.known_refused(&pool);
        if !refused && !short(&pool, &login, DUE_MS) {
            // What Mork knew of a refusal went with its last run, and its first read tells it again.
            return pool != Pool::Codex || !self.limits_read.codex_first_due();
        }
        if pool == Pool::Codex && self.behind_host_turn(key, refused) {
            return false;
        }
        if self.links.logins.tries.get(&pool).is_some_and(|t| t.failed >= TRIES) {
            let (why, cli) = (if refused { "was refused" } else { "is ending" }, pool.cli());
            let reason = format!(
                "the login of {pool} {why} and couldn't be renewed on this host. Check that `{}` runs there and \
                 reaches its provider, or run `{sign_in}`",
                cli.as_str()
            );
            self.apply(&Event::LoginHeld { agent: key.clone(), reason });
            return false;
        }
        self.renew(&pool);
        false
    }

    // The seat whose turn runs Codex on the host, and so renews the shared login by itself.
    fn host_codex(&self) -> Option<AgentKey> {
        let of = |j: &&mork_types::state::Job| {
            let there = j.spec.container.is_none() && j.spec.sandbox.is_none();
            j.settled.is_none() && there && super::watch::cli_of_argv(&j.spec.argv) == Some(Cli::Codex)
        };
        self.state.jobs.values().find(of).map(|j| j.owner.clone())
    }

    // Whether the seat waits for a host turn of Codex to renew the login or end; held once that takes too long.
    fn behind_host_turn(&mut self, key: &AgentKey, refused: bool) -> bool {
        let Some(owner) = self.host_codex() else { return false };
        let new = || Behind { since: clock::instant(), seen: true };
        let wait = self.links.logins.behind.entry(key.clone()).or_insert_with(new);
        wait.seen = true;
        if clock::elapsed(wait.since) >= BEHIND {
            self.links.logins.behind.remove(key);
            let why = if refused { "was refused" } else { "is ending" };
            let reason = format!(
                "the login of Codex {why}, and {owner}'s turn on this host, which renews it at its next request, \
                 hasn't in {} minutes. Mork renews it once no turn of Codex runs on the host",
                BEHIND.as_secs() / 60
            );
            self.apply(&Event::LoginHeld { agent: key.clone(), reason });
        }
        true
    }

    /// A usage read of Codex's ended: the login is renewed if it is due. `refused` is its file as the refused read had it.
    pub(super) fn codex_read(&mut self, refused: Option<Stamp>) {
        if refused.is_some() && self.login_stamps(&Pool::Codex) == [refused] {
            self.links.logins.codex_refused = refused;
        }
        let ends = Login::of(&self.opts.home.logins(), &Pool::Codex).map(|l| l.ends_ms);
        if ends.is_some_and(|at| self.known_refused(&Pool::Codex) || ends_within(at, CODEX_LEAD_MS)) {
            self.renew(&Pool::Codex);
        }
    }

    /// Whether a turn whose access was refused isn't settled yet, because its login's due renewal hasn't ended.
    pub(super) fn refusal_waits(&mut self, id: &JobId, dir: &JobDir) -> bool {
        let of = |j: &&mork_types::state::Job| j.spec.container.is_some() && !j.stop_requested && !j.login_replaced;
        let Some(job) = self.state.jobs.get(id).filter(of) else { return false };
        let (account, launched) = (job.account.clone(), job.auth_stamp.clone());
        self.read_lines(id, dir, false);
        let Some(account) = account else {
            self.note_refused_codex(id, dir);
            return false;
        };
        let pool = Pool::Claude(account.clone());
        let refused = |l: &super::Live| l.stream.auth_expired && !matches!(l.stream.result, Some(Ok(_)));
        if !self.live.get(id).is_some_and(refused) {
            return false;
        }
        let logins = self.opts.home.logins();
        self.views_cache.claude_accounts.reload(&logins);
        let present = self.views_cache.claude_accounts.statuses.get(&account).and_then(|s| s.stamp.clone());
        let since = self.links.logins.refused.get(id).copied();
        let tried = since.is_some_and(|at| self.links.logins.tries.get(&pool).is_some_and(|t| t.last > at));
        let late = since.is_some_and(|at| clock::elapsed(at) > REFUSED);
        if present != launched || tried || late || !due(Login::of(&logins, &pool).and_then(|l| l.ends_ms)) {
            self.links.logins.refused.remove(id);
            return false;
        }
        if since.is_none() {
            self.links.logins.refused.insert(id.clone(), clock::instant());
            self.links.logins.tries.remove(&pool);
        }
        self.renew(&pool);
        true
    }

    // The access of a Codex turn that ends now was refused: the seat's next turn has the login renewed first.
    fn note_refused_codex(&mut self, id: &JobId, dir: &JobDir) {
        let Some(turn) = self.container_turns().into_iter().find(|t| t.job == *id && t.pool == Pool::Codex) else {
            return;
        };
        let checked = dir.exit().ok().flatten().and_then(|e| e.error);
        let Some(live) = self.live.get_mut(id) else { return };
        let said = match &live.stream.result {
            Some(Err(words)) => Some(words),
            Some(Ok(_)) => None,
            None => checked.as_ref(),
        };
        let Some(raw) = said.filter(|words| cli::codex::login_refused(words)).cloned() else { return };
        if live.stream.result.is_some() {
            live.stream.result = Some(Err(format!(
                "Codex's provider refused its login. The seat's next turn has the login renewed on the host first. Codex \
                 said: {raw}"
            )));
        }
        let handed =
            Folder::of(&self.opts.home, &turn.container).ok().and_then(|f| Handed::read(&f.login(), Cli::Codex));
        let present = Login::of(&self.opts.home.logins(), &turn.pool);
        if handed.zip(present).is_some_and(|(h, l)| l.is_in(&h)) {
            self.links.logins.codex_refused = self.login_stamps(&turn.pool).first().copied().flatten();
            self.links.logins.tries.remove(&turn.pool);
        }
    }

    // Starts the pool's renewal, unless one runs, its last try is too recent, or a host turn of Codex renews by itself.
    pub(super) fn renew(&mut self, pool: &Pool) {
        let least = if *pool == Pool::Agy { agy_renewal::DUE_MS } else { DUE_MS };
        let login = Login::of(&self.opts.home.logins(), pool);
        let low = self.known_refused(pool) || login.is_some_and(|l| short(pool, &l, least));
        let wait = if low { AGAIN } else { AGAIN_EARLY };
        let recent = self.links.logins.tries.get(pool).is_some_and(|t| clock::elapsed(t.last) < wait);
        if recent || self.links.logins.running.is_some() || !matches!(self.phase, Phase::Ready) {
            return;
        }
        // A usage read whose Codex ignored the closed address would spend the same refresh token.
        if *pool == Pool::Codex && (self.limits_read.codex_running() || self.host_codex().is_some()) {
            return;
        }
        let home = self.opts.home.clone();
        let run = |op| Run::new(&self.ctx, op);
        // Each holds its login's lock until the CLI has ended. None starts while a sign-in has it, which brings a login
        // of its own.
        let work: Box<dyn FnOnce() -> io::Result<()> + Send> = match pool.clone() {
            Pool::Claude(name) => {
                let (run, held) = (run(Op::RenewClaude(&name)), login_files::try_hold_claude(&home, &name));
                let Some(held) = held.transpose() else { return };
                Box::new(move || held.and_then(|_held| renew_claude(&home, &run, &name)))
            }
            Pool::Codex => {
                let (run, refused) = (run(Op::RenewCodex), self.links.logins.codex_refused);
                Box::new(move || renew_codex(&home, &run, refused))
            }
            Pool::Agy => {
                let Some(held) = agy_login::Trusted::try_begin(&home).transpose() else { return };
                let run = run(Op::RenewAgy);
                Box::new(move || held.and_then(|login| login.renew(&home, &run)))
            }
            Pool::Vibe => {
                let Some(held) = vibe_login::Trusted::try_begin(&home).transpose() else { return };
                let run = run(Op::RenewVibe);
                Box::new(move || held.and_then(|login| login.renew(&home, &run)))
            }
        };
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(work().map_err(|e| e.to_string()));
        });
        self.links.logins.running = Some((pool.clone(), rx));
    }

    fn take_renewal(&mut self) {
        let Some((pool, rx)) = self.links.logins.running.take() else { return };
        match rx.try_recv() {
            Err(TryRecvError::Empty) => self.links.logins.running = Some((pool, rx)),
            Err(TryRecvError::Disconnected) => self.renewal_ended(&pool, Err("its thread ended".into())),
            Ok(ended) => self.renewal_ended(&pool, ended),
        }
    }

    // The login file alone says whether it was renewed: the CLI ends well either way.
    fn renewal_ended(&mut self, pool: &Pool, ended: Result<(), String>) {
        let logins = self.opts.home.logins();
        self.views_cache.claude_accounts.reload(&logins);
        self.publish_screen();
        let login = Login::of(&logins, pool);
        if !self.known_refused(pool) && login.as_ref().is_some_and(|l| !short(pool, l, lead(pool))) {
            self.links.logins.tries.remove(pool);
            if *pool == Pool::Vibe {
                self.views_cache.vibe_checked = None;
            }
            return self.log(&format!("the login of {pool} was renewed"));
        }
        let tries = self.links.logins.tries.entry(pool.clone()).or_insert(Tries { failed: 0, last: clock::instant() });
        (tries.failed, tries.last) = (tries.failed + 1, clock::instant());
        let why = ended.err().unwrap_or_else(|| "its login file shows no new access".into());
        self.log(&format!("the login of {pool} wasn't renewed: {why}"));
        if login.is_none()
            && let Pool::Claude(pool) = pool
        {
            let text = mork_core::agents::models::needs_sign_in(&self.ctx.config, pool);
            self.apply(&Event::EngineSays { place: "main".into(), text, key: None });
        }
    }

    /// Whether a renewal is under way, which a reload waits for.
    pub(super) fn renewing(&self) -> bool {
        self.links.logins.running.is_some()
    }

    pub(super) fn renewing_codex(&self) -> bool {
        matches!(self.links.logins.running, Some((Pool::Codex, _)))
    }

    /// Mork ends: a renewal under way is left to finish, within its own cut.
    pub(super) fn finish_renewal(&mut self) {
        if let Some((pool, rx)) = self.links.logins.running.take() {
            let _ = rx.recv_timeout(cut(&pool) + ENDING);
        }
    }
}

// Claude renews in the pool's own folder: its lock against a host turn's renewal is there.
fn renew_claude(home: &Home, run: &Run, name: &str) -> io::Result<()> {
    let (logins, pool) = (home.logins(), Pool::Claude(name.to_owned()));
    login_files::claude_unlinked(&logins, name)?;
    renewal::claude(run, &|| Login::of(&logins, &pool).is_none_or(|l| !ends_within(l.ends_ms, lead(&pool))))
}

// `refused` is the login file whose access the provider refused: nothing else says that it needs renewing.
fn renew_codex(home: &Home, run: &Run, refused: Option<Stamp>) -> io::Result<()> {
    let login = codex_login::Renewal::begin(home)?;
    let refused = refused.is_some() && login.stamp() == refused;
    let kept = || {
        let (now, changed) = login.now();
        (changed || !refused) && now.is_none_or(|l| !ends_within(l.ends_ms, lead(&Pool::Codex)))
    };
    // Mork's usage read greets it with the same two lines.
    let ended = renewal::codex(run, &LINES[..2], &kept);
    // However it ended: the shared login's refresh token may be spent already.
    match login.publish() {
        Ok(true) => ended,
        Ok(false) => Err(io::Error::other("the login changed meanwhile, or Codex left none")),
        Err(e) => Err(io::Error::new(e.kind(), format!("its renewed login wasn't published: {e}"))),
    }
}

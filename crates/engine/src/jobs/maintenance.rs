//! The account commands that run on the host and in no wall: Mork's own, which renew the logins and read the usage, and
//! the operator's sign-ins. [`Op`] lists them all, so nothing that a seat, a card or a project names can run here.

use std::collections::BTreeMap;
use std::io::{self, BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, ExitStatus, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use mork_types::config::Cli;

use super::context::Context;
use super::launch::{end_guarded, guard, recv_line};
use super::{proclog, procs::libc_sig};
use crate::files::Scratch;
use crate::lock::Lock;
use crate::paths::Home;
use crate::{claude_login, cli, clock, codex_login, seat_homes};

/// One account command.
#[derive(Debug, Clone, Copy)]
pub enum Op<'a> {
    /// Renews the login of the Claude pool it names.
    RenewClaude(&'a str),
    RenewCodex,
    RenewAgy,
    RenewVibe,
    ReadCodex,
    ReadAgy,
    ReadVibe,
    SignIn(Account<'a>),
}

/// What the operator signs in to: a Claude pool, or another CLI's one login.
#[derive(Debug, Clone, Copy)]
pub enum Account<'a> {
    Claude(&'a str),
    Codex,
    Agy,
    Vibe,
}

// In no wall, Claude would also read the project settings and MCP servers of the folders above its own.
const CLAUDE: [&str; 10] = [
    "claude",
    "-p",
    "--input-format",
    "stream-json",
    "--output-format",
    "stream-json",
    "--verbose",
    "--setting-sources",
    "user",
    "--strict-mcp-config",
];

impl Account<'_> {
    fn cli(self) -> Cli {
        match self {
            Self::Claude(_) => Cli::Claude,
            Self::Codex => Cli::Codex,
            Self::Agy => Cli::Agy,
            Self::Vibe => Cli::Vibe,
        }
    }

    fn argv(self) -> &'static [&'static str] {
        match self {
            Self::Claude(_) => &["claude", "--setting-sources", "", "auth", "login"],
            Self::Codex => &["codex", "login"],
            Self::Agy => &["agy", "acp", "--login"],
            Self::Vibe => &["vibe", "--setup"],
        }
    }

    fn env(self, home: &Home, env: &mut BTreeMap<String, String>) {
        env.insert("TERM".into(), std::env::var("TERM").unwrap_or_else(|_| "xterm-256color".into()));
        match self {
            Self::Claude(pool) => {
                let dir = claude_login::dir(home, pool).display().to_string();
                env.insert("CLAUDE_CONFIG_DIR".into(), dir.clone());
                env.insert("CLAUDE_SECURESTORAGE_CONFIG_DIR".into(), dir);
            }
            Self::Vibe => {
                env.insert("VIBE_CLI_OIDC_FLOW".into(), "device".into());
                env.remove("DISPLAY");
                env.remove("WAYLAND_DISPLAY");
            }
            Self::Codex | Self::Agy => {}
        }
    }
}

impl Op<'_> {
    fn cli(self) -> Cli {
        match self {
            Self::RenewClaude(_) => Cli::Claude,
            Self::RenewCodex | Self::ReadCodex => Cli::Codex,
            Self::RenewAgy | Self::ReadAgy => Cli::Agy,
            Self::RenewVibe | Self::ReadVibe => Cli::Vibe,
            Self::SignIn(account) => account.cli(),
        }
    }

    fn argv(self) -> Vec<String> {
        match self {
            Self::RenewClaude(_) => CLAUDE.map(str::to_owned).to_vec(),
            Self::RenewCodex | Self::ReadCodex => cli::codex::app_server(),
            // Its usage read is the one command that renews an ended login and asks no model.
            Self::RenewAgy | Self::ReadAgy => ["agy", "usage", "--json"].map(str::to_owned).to_vec(),
            Self::RenewVibe | Self::ReadVibe => cli::vibe::argv(),
            Self::SignIn(account) => account.argv().iter().map(|a| (*a).to_owned()).collect(),
        }
    }

    // Two sign-ins to Codex can run at once, so each has a folder of its own.
    fn tmp(self) -> String {
        match self {
            Self::SignIn(_) => format!("sign-in-{}", mork_sys::getpid()),
            _ => self.cli().as_str().to_owned(),
        }
    }

    // What the command itself needs, put over the configured environment.
    fn env(self, home: &Home, env: &mut BTreeMap<String, String>) {
        match self.cli() {
            Cli::Vibe => seat_homes::vibe_env(env),
            Cli::Agy => drop(env.insert("AGY_CLI_DISABLE_AUTO_UPDATE".into(), "true".into())),
            Cli::Claude | Cli::Codex => {}
        }
        if let Self::RenewCodex | Self::ReadCodex = self {
            env.insert("CODEX_HOME".into(), codex_login::dir(home).display().to_string());
        }
        if let Self::ReadCodex = self {
            // A stop, a reload or the cut can end the read at any moment, so it must never be renewing the login.
            env.insert("CODEX_REFRESH_TOKEN_URL_OVERRIDE".into(), cli::codex::RENEWS_AT.into());
        }
        if let Self::SignIn(account) = self {
            account.env(home, env);
        }
    }
}

/// An [`Op`] ready to run, in the login home.
#[derive(Debug)]
pub struct Run {
    pub(super) argv: Vec<String>,
    pub(super) env: BTreeMap<String, String>,
    pub(super) cwd: String,
    pub(super) tmp: PathBuf,
    pub(super) root: PathBuf,
}

impl Run {
    pub fn new(ctx: &Context, op: Op<'_>) -> Self {
        let (home, dir) = (&ctx.home, ctx.home.login_home());
        let tmp = home.login_runs().join("tmp").join(op.tmp());
        let mut env = ctx.host_env();
        let pool = if let Op::RenewClaude(pool) = op { Some(pool) } else { None };
        seat_homes::env(home, &dir, pool, &mut env);
        op.env(home, &mut env);
        // Without it a CLI finds the desktop's own bus, and there the operator's keyring.
        env.insert("DBUS_SESSION_BUS_ADDRESS".into(), "unix:path=/dev/null".into());
        env.insert("TMPDIR".into(), tmp.display().to_string());
        Self { argv: op.argv(), env, cwd: dir.display().to_string(), tmp, root: home.root().to_path_buf() }
    }

    pub fn cwd(&self) -> &str {
        &self.cwd
    }

    /// Runs it and has `drive` talk to it. It and all it started have ended before this returns.
    pub fn exchange<T>(
        &self,
        cancel: &Cancel,
        drive: impl FnOnce(Option<ChildStdin>, &Receiver<String>, &mut Started<'_>) -> io::Result<T>,
    ) -> io::Result<T> {
        let _tmp = Scratch::make(self.tmp.clone())?;
        proclog::record(&self.root, "limits", &self.argv, &self.cwd, false);
        let mut cmd = guard(&self.argv);
        cmd.env_clear().envs(&self.env).current_dir(&self.cwd);
        cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
        let mut started = cancel.start(&mut cmd)?;
        let (stdin, rx) = (started.child.stdin.take(), started.lines());
        let result = drive(stdin, &rx, &mut started);
        let result = result.map_err(|e| started.explain(e, &self.argv[0]));
        started.end();
        result
    }

    /// What it printed up to its answer: to the last of `asked`, whose request is number 2, or whole at a successful exit
    /// when nothing is asked. Cut at `cut`.
    pub fn read(&self, asked: &[&str], cut: Duration, cancel: &Cancel) -> io::Result<String> {
        self.exchange(cancel, |stdin, rx, started| {
            // Kept open until the read ends: a server answers while its stdin is open.
            let mut stdin = stdin.filter(|_| !asked.is_empty());
            for line in asked {
                if let Some(input) = stdin.as_mut() {
                    let _ = writeln!(input, "{line}");
                }
            }
            let (start, mut text) = (clock::instant(), String::new());
            while let Some(line) = recv_line(rx, start, cut)? {
                let said = serde_json::from_str::<serde_json::Value>(&line).unwrap_or_default();
                text.push_str(&line);
                text.push('\n');
                if !asked.is_empty() && said.get("id").and_then(serde_json::Value::as_u64) == Some(2) {
                    return Ok(text);
                }
            }
            if !asked.is_empty() {
                return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "the limits read ended with no answer"));
            }
            let late = || Err(io::Error::new(io::ErrorKind::TimedOut, format!("the read was cut after {cut:?}")));
            started.exited(start, cut).unwrap_or_else(late).map(|()| text)
        })
    }
}

#[derive(Debug, Default)]
enum Step {
    #[default]
    Waiting,
    // The guard's PID, until it is reaped.
    Running(i32),
    Over,
}

pub(super) fn not_found(program: &str) -> io::Error {
    let why = format!("`{program}`, or what it runs on, isn't on Mork's `PATH` on this host");
    io::Error::new(io::ErrorKind::NotFound, why)
}

/// Ends one run from another thread, however early.
#[derive(Debug, Default)]
pub struct Cancel(Lock<Step>);

impl Cancel {
    /// Ends the run without waiting for it; one that hasn't started never does.
    pub fn end(&self) {
        let mut step = self.0.lock();
        if let Step::Running(pid) = *step {
            let _ = mork_sys::kill(pid, libc_sig::TERM);
        }
        *step = Step::Over;
    }

    // Starts it under the lock, so an end comes before the start or finds the PID.
    fn start(&self, cmd: &mut Command) -> io::Result<Started<'_>> {
        let mut step = self.0.lock();
        if let Step::Over = *step {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "it was ended before it started"));
        }
        let child = cmd.spawn()?;
        *step = i32::try_from(child.id()).map_or(Step::Over, Step::Running);
        Ok(Started { child, cancel: self })
    }
}

/// A running [`Run`].
#[derive(Debug)]
pub struct Started<'a> {
    child: Child,
    cancel: &'a Cancel,
}

impl Started<'_> {
    /// Its exit, once it has ended.
    pub fn ended(&mut self) -> io::Result<Option<ExitStatus>> {
        let mut step = self.cancel.0.lock();
        let status = self.child.try_wait()?;
        if status.is_some() {
            *step = Step::Over;
        }
        Ok(status)
    }

    /// Waits for its exit within what is left of the cut; none if it outlasts it.
    pub fn exited(&mut self, start: Instant, cut: Duration) -> Option<io::Result<()>> {
        while clock::elapsed(start) < cut {
            match self.ended() {
                Ok(Some(status)) if status.success() => return Some(Ok(())),
                Ok(Some(status)) => return Some(Err(io::Error::other(format!("the read exited {status}")))),
                Ok(None) => clock::sleep(Duration::from_millis(20)),
                Err(e) => return Some(Err(e)),
            }
        }
        None
    }

    fn lines(&mut self) -> Receiver<String> {
        let (tx, rx) = channel();
        if let Some(out) = self.child.stdout.take() {
            std::thread::spawn(move || {
                for line in BufReader::new(out).lines().map_while(Result::ok) {
                    if tx.send(line).is_err() {
                        break;
                    }
                }
            });
        }
        rx
    }

    // A command that isn't there shows only as the guard's exit code, a moment after its output closed.
    fn explain(&mut self, why: io::Error, program: &str) -> io::Error {
        let _ = self.exited(clock::instant(), Duration::from_millis(200));
        match self.ended() {
            Ok(Some(status)) if status.code() == Some(127) => not_found(program),
            _ => why,
        }
    }

    fn end(mut self) {
        *self.cancel.0.lock() = Step::Over;
        end_guarded(&mut self.child);
    }
}

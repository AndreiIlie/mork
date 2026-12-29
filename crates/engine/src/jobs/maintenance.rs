//! The account commands that Mork runs for itself, on the host and in no wall: they renew the logins and read the usage.
//! [`Op`] lists them all, so nothing that a seat, a card or a project names can run here.

use std::collections::BTreeMap;
use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, ExitStatus, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use mork_types::config::Cli;

use super::context::Context;
use super::launch::{end_guarded, guard, recv_line};
use super::{proclog, procs::libc_sig};
use crate::lock::Lock;
use crate::{cli, clock, codex_login, seat_homes};

/// One account command of Mork's own.
#[derive(Debug, Clone, Copy)]
pub enum Op<'a> {
    /// Renews the login of the Claude pool it names.
    RenewClaude(&'a str),
    RenewCodex,
    ReadCodex,
    ReadAgy,
    ReadVibe,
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

impl Op<'_> {
    fn cli(self) -> Cli {
        match self {
            Self::RenewClaude(_) => Cli::Claude,
            Self::RenewCodex | Self::ReadCodex => Cli::Codex,
            Self::ReadAgy => Cli::Agy,
            Self::ReadVibe => Cli::Vibe,
        }
    }

    fn argv(self) -> Vec<String> {
        match self {
            Self::RenewClaude(_) => CLAUDE.map(str::to_owned).to_vec(),
            Self::RenewCodex | Self::ReadCodex => cli::codex::app_server(),
            Self::ReadAgy => ["agy", "usage", "--json"].map(str::to_owned).to_vec(),
            Self::ReadVibe => cli::vibe::argv(),
        }
    }
}

/// An [`Op`] ready to run, in the login home.
#[derive(Debug)]
pub struct Run {
    argv: Vec<String>,
    env: BTreeMap<String, String>,
    cwd: String,
    tmp: PathBuf,
    root: PathBuf,
}

impl Run {
    pub fn new(ctx: &Context, op: Op<'_>) -> Self {
        let (home, dir) = (&ctx.home, ctx.home.login_home());
        let tmp = home.login_runs().join("tmp").join(op.cli().as_str());
        let mut env = ctx.host_env();
        let pool = if let Op::RenewClaude(pool) = op { Some(pool) } else { None };
        seat_homes::env(home, &dir, pool, &mut env);
        if let Op::ReadVibe = op {
            seat_homes::vibe_env(&mut env);
        }
        let mut set = |name: &str, value: String| drop(env.insert(name.into(), value));
        match op {
            Op::ReadAgy => set("AGY_CLI_DISABLE_AUTO_UPDATE", "true".into()),
            Op::RenewCodex => set("CODEX_HOME", codex_login::dir(home).display().to_string()),
            Op::ReadCodex => {
                set("CODEX_HOME", codex_login::dir(home).display().to_string());
                // A stop, a reload or the cut can end the read at any moment, so it must never be renewing the login.
                set("CODEX_REFRESH_TOKEN_URL_OVERRIDE", cli::codex::RENEWS_AT.into());
            }
            Op::RenewClaude(_) | Op::ReadVibe => {}
        }
        // Without it a CLI finds the desktop's own bus, and there the operator's keyring.
        set("DBUS_SESSION_BUS_ADDRESS", "unix:path=/dev/null".into());
        set("TMPDIR", tmp.display().to_string());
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
        let _tmp = Scratch::make(&self.tmp)?;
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

// The command's temporary folder, empty when it starts and gone once it has ended.
struct Scratch<'a>(&'a Path);

impl<'a> Scratch<'a> {
    fn make(at: &'a Path) -> io::Result<Self> {
        match std::fs::remove_dir_all(at) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
        std::fs::DirBuilder::new().recursive(true).mode(0o700).create(at)?;
        Ok(Self(at))
    }
}

impl Drop for Scratch<'_> {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(self.0);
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
            Ok(Some(status)) if status.code() == Some(127) => io::Error::new(
                io::ErrorKind::NotFound,
                format!("`{program}`, or what it runs on, isn't on Mork's `PATH` on this host"),
            ),
            _ => why,
        }
    }

    fn end(mut self) {
        *self.cancel.0.lock() = Step::Over;
        end_guarded(&mut self.child);
    }
}

//! A sign-in on the operator's terminal, on the host. A process of its own does the work, so that ending the command,
//! however abruptly, ends all that the CLI started before the login's lock goes.

use std::io;
use std::os::unix::process::ExitStatusExt;
use std::process::{Child, Command, ExitStatus};
use std::time::Duration;

use super::maintenance::{Run, not_found};
use super::proclog;
use super::procs::{self, libc_sig};
use crate::clock;
use crate::files::Scratch;

const EACH: Duration = Duration::from_millis(20);
// The terminal's signals reach the CLI too, so it is first left to end its own way.
const OWN_WAY: Duration = Duration::from_secs(1);
const AFTER_TERM: Duration = Duration::from_secs(5);
const AFTER_KILL: Duration = Duration::from_secs(10);

/// Runs `work` in a process forked from this one, in the same foreground group, and returns its exit code. A signal that
/// ends this process ends that one, which can tidy up first. Sound only before any thread starts.
pub fn apart(work: impl FnOnce() -> i32) -> io::Result<i32> {
    let me = mork_sys::getpid();
    let pid = match mork_sys::fork()? {
        mork_sys::ForkOutcome::Child => {
            let code = mork_sys::keep_for(me).map_or_else(
                |e| {
                    eprintln!("{e}");
                    1
                },
                |()| work(),
            );
            std::process::exit(code)
        }
        mork_sys::ForkOutcome::Parent(pid) => pid,
    };
    mork_sys::install_end_flag()?;
    let mut passed_on = false;
    loop {
        if let Some(code) = mork_sys::try_reap(pid)? {
            return Ok(code);
        }
        if mork_sys::term_requested() && !passed_on {
            mork_sys::kill(pid, libc_sig::TERM)?;
            passed_on = true;
        }
        clock::sleep(EACH);
    }
}

impl Run {
    /// Runs it on the terminal, within [`apart`], and returns its exit code, 128 plus a signal's number. It and all it
    /// started have ended before this returns. From here on the operator's signals no longer end this process.
    pub fn attended(&self) -> io::Result<i32> {
        let _tmp = Scratch::make(self.tmp.clone())?;
        let (program, args) = self.argv.split_first().ok_or_else(|| io::Error::other("empty argv"))?;
        proclog::record(&self.root, "login", &self.argv, &self.cwd, false);
        let mut cmd = Command::new(program);
        cmd.args(args).env_clear().envs(&self.env).current_dir(&self.cwd);
        mork_sys::prepare_foreground_spawn(&mut cmd);
        mork_sys::install_end_flag()?;
        let mut child =
            cmd.spawn().map_err(|e| if e.kind() == io::ErrorKind::NotFound { not_found(program) } else { e })?;
        let ended = until_ended(&mut child);
        let left = end_rest();
        if left > 0 {
            return Err(io::Error::other(format!("{left} of the processes of `{program}` wouldn't end")));
        }
        let status = ended?.map_or_else(|| child.wait(), Ok)?;
        Ok(status.code().or_else(|| status.signal().map(|s| 128 + s)).unwrap_or(1))
    }
}

// Its end; none once the operator ended the sign-in and only a kill is left.
fn until_ended(child: &mut Child) -> io::Result<Option<ExitStatus>> {
    while !mork_sys::term_requested() {
        if let Some(status) = child.try_wait()? {
            return Ok(Some(status));
        }
        clock::sleep(EACH);
    }
    if let Some(status) = within(child, OWN_WAY)? {
        return Ok(Some(status));
    }
    procs::signal_all(&started(), libc_sig::TERM);
    within(child, AFTER_TERM)
}

fn within(child: &mut Child, limit: Duration) -> io::Result<Option<ExitStatus>> {
    let since = clock::instant();
    while clock::elapsed(since) < limit {
        if let Some(status) = child.try_wait()? {
            return Ok(Some(status));
        }
        clock::sleep(EACH);
    }
    Ok(None)
}

// Everything this process started that still runs: it adopts what a descendant leaves behind.
fn started() -> Vec<i32> {
    let me = mork_sys::getpid();
    let of = |p: &i32| *p != me && !procs::is_zombie(*p) && procs::descends_from(*p, me);
    procs::all_pids().into_iter().filter(of).collect()
}

// Kills what is left, pass after pass, as one that is killed may have started another meanwhile.
fn end_rest() -> usize {
    let kill = || {
        let left = started();
        procs::signal_all(&left, libc_sig::KILL);
        left
    };
    procs::wait_until_gone(AFTER_KILL, kill).len()
}

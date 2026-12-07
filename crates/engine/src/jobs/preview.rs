//! A card's preview worker (fac-196), mock host (fac-258) or map host (fac-946): one long-lived walled process, no
//! turn's, its output logged in its clone or read by the engine. Its guard ends it with the app.

use std::io::{self, BufRead, BufReader, Read};
use std::path::Path;
use std::process::{Child, ExitStatus, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::time::Duration;

use mork_types::job::{JobSpec, WallMode};

use super::procs::libc_sig;
use super::{launch, proclog, wall};
use crate::clock;

/// A running worker; dropping it ends it.
pub struct Worker {
    child: Child,
    group: i32,
}

/// Starts `command`, a `kind` of worker, in `spec`'s wall under a guard leading its own group, its output appended
/// to the clone's `log`: opened by the walled shell, or beneath the clone with no link followed when unwalled.
pub fn start(home_root: &Path, spec: &JobSpec, kind: &str, log: &str, command: &str) -> io::Result<Worker> {
    let walled = spec.wall != WallMode::None;
    let started = format!("echo 'mork: {kind} started at {}'", clock::now_ms());
    let script =
        if walled { format!("exec >>{log} 2>&1; {started}; {command}") } else { format!("{started}; {command}") };
    let mut spec = spec.clone();
    spec.argv = vec!["sh".into(), "-c".into(), script];
    let argv = if walled { wall::argv_short(&spec) } else { spec.argv.clone() };
    proclog::record(home_root, kind, &argv, &spec.cwd, walled);
    let (out, err) = if walled {
        (Stdio::null(), Stdio::null())
    } else {
        let f = mork_sys::append_beneath(Path::new(spec.host_cwd()), Path::new(log))?;
        (Stdio::from(f.try_clone()?), Stdio::from(f))
    };
    let mut cmd = launch::guard(&argv);
    launch::without_git_env(&mut cmd);
    if !walled {
        cmd.env_clear().envs(&spec.env).current_dir(&spec.cwd);
    }
    let child = cmd.stdin(Stdio::null()).stdout(out).stderr(err).spawn()?;
    // Never 0: a signal to group 0 would reach the app's own group.
    let group = i32::try_from(child.id()).unwrap_or(i32::MAX);
    Ok(Worker { child, group })
}

/// What a worker [`start_read`] started prints: its first line on stdout, and the end of its stderr once that closes.
pub struct Said {
    first: Receiver<String>,
    last: Receiver<String>,
}

impl Said {
    /// Its first stdout line, once it printed one.
    pub fn first(&self) -> Option<String> {
        self.first.try_recv().ok()
    }

    /// The end of its stderr, waiting up to `wait` for it to close.
    pub fn last(&self, wait: Duration) -> String {
        self.last.recv_timeout(wait).unwrap_or_default()
    }
}

// How much of a worker's stderr is kept: the end of it says why it stopped.
const KEPT: usize = 4096;

/// Starts `spec`'s argv, a `kind` of worker, in its wall under a guard leading its own group, as [`start`] does, its
/// output read instead of logged: both streams drained to their end, so it never stalls on a full pipe.
pub fn start_read(home_root: &Path, spec: &JobSpec, kind: &str) -> io::Result<(Worker, Said)> {
    let walled = spec.wall != WallMode::None;
    let argv = if walled { wall::argv_short(spec) } else { spec.argv.clone() };
    proclog::record(home_root, kind, &argv, &spec.cwd, walled);
    let mut cmd = launch::guard(&argv);
    launch::without_git_env(&mut cmd);
    if !walled {
        cmd.env_clear().envs(&spec.env).current_dir(&spec.cwd);
    }
    let mut child = cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
    let said = Said { first: first_line(child.stdout.take()), last: last_words(child.stderr.take()) };
    // Never 0: a signal to group 0 would reach the app's own group.
    let group = i32::try_from(child.id()).unwrap_or(i32::MAX);
    Ok((Worker { child, group }, said))
}

fn first_line(out: Option<impl Read + Send + 'static>) -> Receiver<String> {
    let (tx, rx) = mpsc::channel();
    if let Some(out) = out {
        std::thread::spawn(move || {
            let mut out = BufReader::new(out);
            let mut line = String::new();
            if out.read_line(&mut line).is_ok_and(|n| n > 0) {
                let _ = tx.send(line);
            }
            let _ = io::copy(&mut out, &mut io::sink());
        });
    }
    rx
}

fn last_words(err: Option<impl Read + Send + 'static>) -> Receiver<String> {
    let (tx, rx) = mpsc::channel();
    if let Some(mut err) = err {
        std::thread::spawn(move || {
            let (mut kept, mut buf) = (Vec::new(), [0u8; KEPT]);
            while let Ok(n) = err.read(&mut buf) {
                if n == 0 {
                    break;
                }
                kept.extend_from_slice(buf.get(..n).unwrap_or_default());
                kept.drain(..kept.len().saturating_sub(KEPT));
            }
            let _ = tx.send(String::from_utf8_lossy(&kept).trim().to_owned());
        });
    }
    rx
}

impl Worker {
    /// How it ended, once it has.
    pub fn exited(&mut self) -> Option<io::Result<ExitStatus>> {
        self.child.try_wait().transpose()
    }
}

impl Drop for Worker {
    // Its guard kills what it started on SIGTERM; what is left of its group goes after a grace.
    fn drop(&mut self) {
        if matches!(self.child.try_wait(), Ok(None)) {
            let _ = mork_sys::kill(-self.group, libc_sig::TERM);
            let ends = clock::instant();
            while matches!(self.child.try_wait(), Ok(None)) && clock::elapsed(ends) < Duration::from_secs(3) {
                clock::sleep(Duration::from_millis(10));
            }
            let _ = mork_sys::kill(-self.group, libc_sig::KILL);
        }
        let _ = self.child.wait();
    }
}

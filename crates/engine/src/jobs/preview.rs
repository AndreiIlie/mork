//! A card's preview worker (fac-196), or its mock host (fac-258): one long-lived walled process,
//! the engine's own and no turn's, its output appended to its clone's log. Its guard ends it with the app.

use std::io;
use std::path::Path;
use std::process::{Child, ExitStatus, Stdio};
use std::time::Duration;

use mork_types::job::JobSpec;

use super::procs::libc_sig;
use super::{launch, proclog, wall};
use crate::clock;

/// A running worker; dropping it ends it.
pub struct Worker {
    child: Child,
    group: i32,
}

/// `command` as a shell runs it, its output and when it started appended to `log`.
pub fn logged(kind: &str, log: &str, command: &str) -> [String; 3] {
    let started = format!("echo 'mork: {kind} started at {}'", clock::now_ms());
    ["sh".into(), "-c".into(), format!("exec >>{log} 2>&1; {started}; {command}")]
}

/// Starts `command`, a `kind` of worker, in `spec`'s wall under a guard leading its own group, its output appended
/// to the clone's `log`, opened by the walled shell.
pub fn start(home_root: &Path, spec: &JobSpec, kind: &str, log: &str, command: &str) -> io::Result<Worker> {
    let mut spec = spec.clone();
    spec.argv = logged(kind, log, command).into();
    let argv = wall::argv_short(&spec);
    proclog::record(home_root, kind, &argv, &spec.cwd, true);
    Worker::run(&argv)
}

impl Worker {
    /// Runs `argv` under a guard, which ends with the thread that calls this.
    pub fn run(argv: &[String]) -> io::Result<Self> {
        let mut cmd = launch::guard(argv);
        launch::without_git_env(&mut cmd);
        let child = cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()?;
        // Never 0: a signal to group 0 would reach the app's own group.
        let group = i32::try_from(child.id()).unwrap_or(i32::MAX);
        Ok(Self { child, group })
    }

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

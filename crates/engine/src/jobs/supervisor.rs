//! `mork supervise <job folder>` (1.4.1, 1.4.3): owns one of Mork's own jobs on the host, a container's
//! candidate or build, recording its end alive or not.

use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::process::ExitStatusExt;
use std::path::Path;
use std::process::{Child, Command, ExitStatus};
use std::time::Duration;

use mork_types::job::{Claim, ExitRecord, JobSpec, Launch, RunInfo};

use super::folder::JobDir;
use super::{proclog, procs, slice};
use crate::{clock, files};

/// The supervisor's entry: detach (fork, new session, fork), then own the job.
/// Returns the exit code of the process that called it.
pub fn main(dir: &Path) -> i32 {
    if let Some(code) = detached() {
        return code;
    }
    let job = JobDir::new(dir);
    if let (Ok(null), Ok(log)) =
        (File::open("/dev/null"), OpenOptions::new().create(true).append(true).open(job.sup_log()))
    {
        let _ = mork_sys::redirect_stdio(&null, &log);
    }
    match own(&job) {
        Ok(()) => std::process::exit(0),
        Err(e) => {
            eprintln!("supervisor: {e}");
            std::process::exit(1)
        }
    }
}

/// Detaches the calling process (fork, new session, fork): the code its caller exits with, none in the detached one.
/// Sound only before any thread starts.
pub fn detached() -> Option<i32> {
    match mork_sys::fork() {
        Ok(mork_sys::ForkOutcome::Parent(_)) => return Some(0),
        Ok(mork_sys::ForkOutcome::Child) => {}
        Err(_) => return Some(1),
    }
    if mork_sys::setsid().is_err() {
        std::process::exit(1);
    }
    match mork_sys::fork() {
        Ok(mork_sys::ForkOutcome::Parent(_)) => std::process::exit(0),
        Ok(mork_sys::ForkOutcome::Child) => None,
        Err(_) => std::process::exit(1),
    }
}

fn own(job: &JobDir) -> io::Result<()> {
    let lock = OpenOptions::new().create(true).truncate(false).read(true).write(true).open(job.lock())?;
    if !mork_sys::try_lock_exclusive(&lock)? {
        return Ok(()); // another supervisor owns the job
    }
    if !claim(job)? {
        return Ok(()); // claimed by a supervisor that died: recovery records it cut
    }
    mork_sys::install_term_flag()?;
    let spec = job.spec()?.ok_or_else(|| io::Error::other("no job.json"))?;
    let mut exit =
        ExitRecord { code: None, signal: None, ended_ms: 0, stopped: false, left: Vec::new(), error: None, lost: None };
    match start(job, &spec) {
        Ok((mut child, group)) => {
            let (status, stopped) = watch_child(&spec, group, &mut child)?;
            (exit.code, exit.signal, exit.stopped) = (status.code(), status.signal(), stopped);
            // Nothing of the job outlives it (1.4.4.3).
            exit.left = end(&spec, group);
        }
        Err(e) => exit.error = Some(e.to_string()),
    }
    exit.ended_ms = clock::now_ms();
    files::write_json(&job.exit_path(), &exit)
}

fn watch_child(spec: &JobSpec, group: i32, child: &mut Child) -> io::Result<(ExitStatus, bool)> {
    let mut stopped = false;
    loop {
        if let Some(st) = child.try_wait()? {
            return Ok((st, stopped));
        }
        if mork_sys::term_requested() && !stopped {
            stopped = true;
            end(spec, group);
        }
        clock::sleep(Duration::from_millis(25));
    }
}

pub(super) fn claim(job: &JobDir) -> io::Result<bool> {
    let f = OpenOptions::new().write(true).create_new(true).mode(0o600).open(job.claim_path());
    let mut f = match f {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => return Ok(false),
        Err(e) => return Err(e),
    };
    let pid = mork_sys::getpid();
    let c = Claim { pid, start_time: procs::start_time(pid).unwrap_or(0), boot_id: procs::boot_id() };
    f.write_all(&serde_json::to_vec(&c).map_err(io::Error::other)?)?;
    f.sync_all()?;
    Ok(true)
}

// The job's process, which leads the group returned.
fn start(job: &JobDir, spec: &JobSpec) -> io::Result<(Child, i32)> {
    // The bus that `systemd-run` needs is left out of the job's environment.
    let bus: Vec<(&str, String)> = slice::BUS_VARS
        .into_iter()
        .filter(|v| spec.launch == Launch::Slice && !spec.env.contains_key(*v))
        .filter_map(|v| Some((v, std::env::var(v).ok()?)))
        .collect();
    let argv = slice::wrap(spec.launch, spec.argv.clone(), &bus.iter().map(|b| b.0).collect::<Vec<_>>());
    let (program, args) = argv.split_first().ok_or_else(|| io::Error::other("empty argv"))?;
    let mut cmd = Command::new(program);
    cmd.args(args).stdin(File::open(job.stdin())?).stdout(append(&job.out())?).stderr(append(&job.err())?);
    cmd.env_clear().envs(&spec.env).envs(bus).current_dir(&spec.cwd);
    if let Some(home) = job.dir.parent().and_then(Path::parent) {
        proclog::record(home, spec.kind.as_str(), &argv, &spec.cwd);
    }
    // A process the job detaches (`( cmd & )`, `setsid`) is adopted here, so it stays the job's to end (fac-25).
    mork_sys::set_child_subreaper()?;
    mork_sys::prepare_child_spawn(&mut cmd, None);
    let child = cmd.spawn()?;
    let pid = child.id().cast_signed();
    let start = procs::start_time(pid).unwrap_or(0);
    let run = RunInfo {
        bwrap_pid: pid,
        bwrap_start: start,
        init_pid: pid,
        init_start: start,
        pidns: String::new(),
        pgid: Some(pid),
    };
    files::write_json(&job.run_path(), &run)?;
    Ok((child, pid))
}

fn append(p: &Path) -> io::Result<File> {
    OpenOptions::new().create(true).append(true).open(p)
}

fn end(spec: &JobSpec, group: i32) -> Vec<i32> {
    procs::end_job(Some(group), spec.id.as_str(), Some(mork_sys::getpid()))
}

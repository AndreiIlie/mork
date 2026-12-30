//! `mork supervise <job folder>` (1.4.1, 1.4.3): owns one job outside its wall, recording its end alive or not.
//! Single-threaded for its whole life, so the wall's parent-death signal stays tied to it.

use std::collections::BTreeSet;
use std::fs::{File, OpenOptions};
use std::io::{self, BufRead, BufReader, Write};
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::time::Duration;

use mork_types::job::{Claim, ExitRecord, JobSpec, Launch, RunInfo, WallMode};
use mork_types::sandbox::Task;

use super::folder::JobDir;
use super::{feed, proclog, procs, slice, wall};
use crate::{clock, files};

type Feed = feed::Feed<ChildStdin>;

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
    let started = fed(job, &spec).and_then(|f| Ok((f, start(job, &spec)?)));
    let (mut feed, started) = match started {
        Ok(s) => s,
        Err(e) => return record_exit(job, None, false, Vec::new(), Some(e.to_string())),
    };
    let Started { mut child, run, _status, _proxy } = started;
    if let Some(f) = feed.as_mut() {
        f.attach(child.stdin.take());
    }
    let (status, stopped) = watch_child(job, &spec, &run, &mut child, &mut feed)?;
    let left = finish(&spec, &run);
    // A client that died leaves its Claude running: with no end recorded, the engine starts another for it.
    if spec.sandbox.is_some() && !job.turn()?.is_some_and(|t| t.ended) {
        return Ok(());
    }
    use std::os::unix::process::ExitStatusExt;
    let exit = ExitRecord {
        code: status.code(),
        signal: status.signal(),
        ended_ms: clock::now_ms(),
        stopped,
        left,
        error: feed.as_ref().and_then(Feed::refused).map(str::to_owned),
        lost: None,
    };
    drop(_proxy);
    files::write_json(&job.exit_path(), &exit)
}

fn fed(job: &JobDir, spec: &JobSpec) -> io::Result<Option<Feed>> {
    let Some(live) = &spec.live else { return Ok(None) };
    // A sandbox's Claude may have its task from an earlier client.
    let given = spec.sandbox.is_some() && job.turn()?.is_some_and(|t| t.task != Task::None);
    let given = given.then(|| feed::delivered(job, &BTreeSet::new()).into_iter().map(|(seq, _)| seq).collect());
    Feed::new(job, live, feed::Before { given, ..Default::default() }).map(Some)
}

fn watch_child(
    job: &JobDir,
    spec: &JobSpec,
    run: &RunInfo,
    child: &mut Child,
    feed: &mut Option<Feed>,
) -> io::Result<(std::process::ExitStatus, bool)> {
    let mut stopped = false;
    let mut interrupt_at: Option<std::time::Instant> = None;
    loop {
        if let Some(st) = child.try_wait()? {
            return Ok((st, stopped));
        }
        if let Some(f) = feed.as_mut() {
            f.step(job);
        }
        if mork_sys::term_requested() && !stopped {
            stopped = true;
            if feed.as_mut().is_some_and(Feed::interrupt) {
                interrupt_at = Some(clock::instant());
                if let Some(f) = feed.as_mut() {
                    f.step(job);
                }
            } else {
                end(spec, run);
            }
        }
        if let Some(at) = interrupt_at
            && (feed.as_ref().is_none_or(Feed::done) || clock::elapsed(at) >= Duration::from_secs(2))
        {
            interrupt_at = None;
            end(spec, run);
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

struct Started {
    child: Child,
    run: RunInfo,
    // bwrap's status pipe, kept open until it exits: it writes the exit code there last.
    _status: Option<BufReader<io::PipeReader>>,
    _proxy: Option<Proxy>,
}

fn start(job: &JobDir, spec: &JobSpec) -> io::Result<Started> {
    // No wall is a seat's own (fac-25), written by the engine as the rest of job.json is.
    let walled = spec.wall != WallMode::None;
    let argv = if walled {
        wall::argv(spec)
    } else if spec.sandbox.is_some() {
        vec![spec.mork_bin.clone(), "sandbox-turn".into(), job.dir.display().to_string()]
    } else {
        spec.argv.clone()
    };
    // bwrap clears its environment itself; unwalled, the bus `systemd-run` needs is left out of the job's.
    let bus: Vec<(&str, String)> = slice::BUS_VARS
        .into_iter()
        .filter(|v| !walled && spec.launch == Launch::Slice && !spec.env.contains_key(*v))
        .filter_map(|v| Some((v, std::env::var(v).ok()?)))
        .collect();
    let argv = slice::wrap(spec.launch, argv, &bus.iter().map(|b| b.0).collect::<Vec<_>>());
    let (program, args) = argv.split_first().ok_or_else(|| io::Error::other("empty argv"))?;
    let mut cmd = Command::new(program);
    // A live turn's prompt and messages are spoken to it as it runs (fac-389).
    let stdin = if spec.live.is_some() { Stdio::piped() } else { Stdio::from(File::open(job.stdin())?) };
    cmd.args(args).stdin(stdin).stdout(Stdio::from(append(&job.out())?)).stderr(Stdio::from(append(&job.err())?));
    if !walled {
        let cwd = if spec.sandbox.is_some() { "/" } else { spec.cwd.as_str() };
        cmd.env_clear().envs(&spec.env).envs(bus).current_dir(cwd);
    }
    if let Some(home) = job.dir.parent().and_then(Path::parent) {
        proclog::record(home, spec.kind.as_str(), &argv, &spec.cwd, walled);
    }
    if !walled {
        return start_unwalled(job, cmd);
    }
    let bridge = spec.net.as_ref().map(|_| Proxy::start(job, spec)).transpose()?;
    start_walled(job, cmd, bridge)
}

struct Proxy(Child);

impl Proxy {
    fn start(job: &JobDir, spec: &JobSpec) -> io::Result<(Self, UnixStream)> {
        let (host, wall) = UnixStream::pair()?;
        let argv = vec![spec.mork_bin.clone(), "wall-proxy".into(), job.dir.display().to_string()];
        let argv = slice::wrap(spec.launch, argv, &[]);
        let mut cmd = Command::new(&argv[0]);
        cmd.args(&argv[1..]).stdin(Stdio::from(OwnedFd::from(host)));
        mork_sys::prepare_wall_spawn(&mut cmd, None, false);
        Ok((Self(cmd.spawn()?), wall))
    }
}

impl Drop for Proxy {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn start_walled(job: &JobDir, mut cmd: Command, bridge: Option<(Proxy, UnixStream)>) -> io::Result<Started> {
    let (reader, writer) = io::pipe()?;
    if let Some((_, socket)) = &bridge {
        mork_sys::prepare_bridge_spawn(&mut cmd, writer.as_raw_fd(), socket.as_raw_fd());
    } else {
        mork_sys::prepare_wall_spawn(&mut cmd, Some(writer.as_raw_fd()), false);
    }
    let mut child = cmd.spawn()?;
    let proxy = bridge.map(|(proxy, _)| proxy);
    drop(writer);
    let mut status = BufReader::new(reader);
    let mut line = String::new();
    status.read_line(&mut line)?;
    let init = serde_json::from_str::<serde_json::Value>(&line)
        .ok()
        .and_then(|v| v.get("child-pid")?.as_i64())
        .and_then(|p| i32::try_from(p).ok());
    let Some(init) = init else {
        let _ = child.kill();
        let _ = child.wait();
        let err = std::fs::read_to_string(job.err()).unwrap_or_default();
        return Err(io::Error::other(format!("the wall didn't start: {}", err.trim())));
    };
    // The wall must have a pid namespace of its own: else the "job's processes" would be
    // everyone's in the supervisor's (M0.1). Kill what was started, and signal nothing else.
    let own = procs::pidns(mork_sys::getpid());
    match procs::pidns(init) {
        Some(ns) if Some(&ns) != own.as_ref() => {}
        _ => {
            let _ = child.kill();
            let _ = child.wait();
            return Err(io::Error::other("the wall didn't form: its init has no pid namespace of its own"));
        }
    }
    let bwrap = child.id().cast_signed();
    let run = RunInfo {
        bwrap_pid: bwrap,
        bwrap_start: procs::start_time(bwrap).unwrap_or(0),
        init_pid: init,
        init_start: procs::start_time(init).unwrap_or(0),
        pidns: procs::pidns(init).unwrap_or_default(),
        pgid: None,
    };
    files::write_json(&job.run_path(), &run)?;
    Ok(Started { child, run, _status: Some(status), _proxy: proxy })
}

fn start_unwalled(job: &JobDir, mut cmd: Command) -> io::Result<Started> {
    // A process the job detaches (`( cmd & )`, `setsid`) is adopted here, so it stays the job's to
    // know (`identity`) and to end (fac-25).
    mork_sys::set_child_subreaper()?;
    mork_sys::prepare_wall_spawn(&mut cmd, None, true);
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
    Ok(Started { child, run, _status: None, _proxy: None })
}

fn append(p: &Path) -> io::Result<File> {
    OpenOptions::new().create(true).append(true).open(p)
}

fn end(spec: &JobSpec, run: &RunInfo) {
    if spec.sandbox.is_some() {
        // Never killed: it ends once Docker shows its Claude gone.
        let _ = mork_sys::kill(run.init_pid, procs::libc_sig::TERM);
    } else if spec.wall == WallMode::None {
        let _ = procs::end_unwalled(run.pgid, spec.id.as_str(), Some(mork_sys::getpid()));
    } else {
        let _ = procs::end_walled(&run.pidns, run.init_pid);
    }
}

// Nothing of the job outlives it (1.4.4.3).
fn finish(spec: &JobSpec, run: &RunInfo) -> Vec<i32> {
    if spec.wall == WallMode::None {
        return procs::end_unwalled(run.pgid, spec.id.as_str(), Some(mork_sys::getpid()));
    }
    if run.pidns.is_empty() || procs::pidns(mork_sys::getpid()).as_deref() == Some(run.pidns.as_str()) {
        return Vec::new();
    }
    let alive =
        || -> Vec<i32> { procs::in_namespace(&run.pidns).into_iter().filter(|&p| !procs::is_zombie(p)).collect() };
    let left = procs::wait_until_gone(Duration::from_secs(2), alive);
    if left.is_empty() {
        return left;
    }
    procs::end_walled(&run.pidns, run.init_pid)
}

fn record_exit(
    job: &JobDir,
    code: Option<i32>,
    stopped: bool,
    left: Vec<i32>,
    error: Option<String>,
) -> io::Result<()> {
    let exit = ExitRecord { code, signal: None, ended_ms: clock::now_ms(), stopped, left, error, lost: None };
    files::write_json(&job.exit_path(), &exit)
}

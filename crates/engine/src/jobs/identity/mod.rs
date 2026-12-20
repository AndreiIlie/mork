//! Who a peer of `agent.sock` is (1.5.4): the job whose wall its pid lives in, read from the
//! job folders on the connection's own thread, so the engine never waits on it.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use mork_types::job::{Claim, RunInfo, WallMode};
use mork_types::{AgentKey, JobId};

use super::folder::JobDir;
use super::procs::{self, ProcStat};
use crate::clock;

#[cfg(test)]
mod tests;

const WAIT_LIMIT: Duration = Duration::from_secs(5);
const WAIT_STEP: Duration = Duration::from_millis(50);

/// The owner of the running job whose wall holds `pid`, and that job: by live walled namespace, or unwalled
/// by descent from the job's supervisor (fac-25). One still launching is waited for, 5 s; `None` if in no job.
pub fn of_peer(jobs_dir: &Path, pid: i32) -> Option<(AgentKey, JobId)> {
    let mut probe = RealProbe::new();
    of_peer_with(jobs_dir, pid, &mut probe)
}

/// The unwalled job a peer of `mork.sock` runs in, if any (fac-25): that agent's, never
/// The operator's, whichever socket it reaches.
pub fn of_unwalled_peer(jobs_dir: &Path, pid: i32) -> Option<(AgentKey, JobId)> {
    let probe = RealProbe::new();
    of_unwalled_peer_with(jobs_dir, pid, &probe)
}

trait Probe {
    fn self_pid(&self) -> i32;
    fn boot_id(&self) -> String;
    fn pidns(&self, pid: i32) -> Option<String>;
    fn proc_stat(&self, pid: i32) -> Option<ProcStat>;
    fn start_time(&self, pid: i32) -> Option<u64>;
    fn descends_from(&self, pid: i32, ancestor: i32) -> bool;
    fn lock_held(&self, dir: &JobDir) -> bool;
    fn entries(&self, jobs_dir: &Path) -> Option<Vec<PathBuf>>;
    fn timed_out(&self, limit: Duration) -> bool;
    fn pause(&mut self, step: Duration);
}

struct RealProbe {
    started: Instant,
}

impl RealProbe {
    fn new() -> Self {
        Self { started: clock::instant() }
    }
}

impl Probe for RealProbe {
    fn self_pid(&self) -> i32 {
        mork_sys::getpid()
    }

    fn boot_id(&self) -> String {
        procs::boot_id()
    }

    fn pidns(&self, pid: i32) -> Option<String> {
        procs::pidns(pid)
    }

    fn proc_stat(&self, pid: i32) -> Option<ProcStat> {
        procs::stat(pid)
    }

    fn start_time(&self, pid: i32) -> Option<u64> {
        procs::start_time(pid)
    }

    fn descends_from(&self, pid: i32, ancestor: i32) -> bool {
        procs::descends_from(pid, ancestor)
    }

    fn lock_held(&self, dir: &JobDir) -> bool {
        dir.lock_held()
    }

    fn entries(&self, jobs_dir: &Path) -> Option<Vec<PathBuf>> {
        std::fs::read_dir(jobs_dir).ok().map(|rd| rd.flatten().map(|e| e.path()).collect())
    }

    fn timed_out(&self, limit: Duration) -> bool {
        clock::elapsed(self.started) > limit
    }

    fn pause(&mut self, step: Duration) {
        clock::sleep(step);
    }
}

struct WalledPeer {
    start_time: u64,
    pidns: String,
}

enum Scan {
    Matched((AgentKey, JobId)),
    Pending,
    Ambiguous,
    None,
}

enum Entry {
    Skip,
    Unwalled((AgentKey, JobId)),
    WalledMatch((AgentKey, JobId)),
    WalledPending,
}

enum WalledJob {
    Skip,
    Pending,
    Match,
}

fn of_peer_with(jobs_dir: &Path, pid: i32, probe: &mut impl Probe) -> Option<(AgentKey, JobId)> {
    let ns = probe.pidns(pid);
    let host_ns = probe.pidns(probe.self_pid());
    // An unwalled job's processes share the engine's namespace: a walled peer is never one of them,
    // whatever `MORK_JOB` it sets.
    let host = ns.is_some() && host_ns == ns;
    let peer = walled_peer(pid, ns.as_deref(), host_ns.as_deref(), probe);
    let mut waited = false;
    loop {
        if waited && !peer.as_ref().is_some_and(|p| peer_still_live(pid, p, probe)) {
            return None;
        }
        match scan(jobs_dir, pid, host, peer.as_ref(), probe) {
            Scan::Matched(found) => return Some(found),
            Scan::Ambiguous | Scan::None => return None,
            Scan::Pending => {
                if probe.timed_out(WAIT_LIMIT) {
                    return None;
                }
                probe.pause(WAIT_STEP);
                waited = true;
            }
        }
    }
}

fn of_unwalled_peer_with(jobs_dir: &Path, pid: i32, probe: &impl Probe) -> Option<(AgentKey, JobId)> {
    let ns = probe.pidns(pid);
    let host = ns.is_some() && probe.pidns(probe.self_pid()) == ns;
    match scan(jobs_dir, pid, host, None, probe) {
        Scan::Matched(found) => Some(found),
        Scan::Pending | Scan::Ambiguous | Scan::None => None,
    }
}

fn walled_peer(pid: i32, ns: Option<&str>, host_ns: Option<&str>, probe: &impl Probe) -> Option<WalledPeer> {
    if pid <= 0 {
        return None;
    }
    let peer_ns = ns.filter(|s| !s.is_empty())?;
    let host_ns = host_ns.filter(|s| !s.is_empty())?;
    if peer_ns == host_ns {
        return None;
    }
    let stat = probe.proc_stat(pid).filter(|s| s.is_alive() && s.start_time > 0)?;
    Some(WalledPeer { start_time: stat.start_time, pidns: peer_ns.to_owned() })
}

fn peer_still_live(pid: i32, peer: &WalledPeer, probe: &impl Probe) -> bool {
    probe.proc_stat(pid).is_some_and(|s| s.is_alive() && s.start_time == peer.start_time)
        && probe.pidns(pid).as_deref() == Some(peer.pidns.as_str())
}

fn scan(jobs_dir: &Path, pid: i32, host: bool, peer: Option<&WalledPeer>, probe: &impl Probe) -> Scan {
    let Some(entries) = probe.entries(jobs_dir) else { return Scan::None };
    let boot = probe.boot_id();
    let walled = peer.filter(|_| !boot.is_empty());
    let mut found: Option<(AgentKey, JobId)> = None;
    let mut pending = false;
    for path in entries {
        match scan_entry(&JobDir::new(path), pid, host, &boot, walled, probe) {
            Entry::Skip => {}
            Entry::Unwalled(matched) => return Scan::Matched(matched),
            Entry::WalledPending => pending = true,
            Entry::WalledMatch(matched) => {
                if found.is_some() {
                    return Scan::Ambiguous;
                }
                found = Some(matched);
            }
        }
    }
    match found {
        Some(matched) => Scan::Matched(matched),
        None if pending => Scan::Pending,
        None => Scan::None,
    }
}

fn scan_entry(
    dir: &JobDir,
    pid: i32,
    host: bool,
    boot: &str,
    walled: Option<&WalledPeer>,
    probe: &impl Probe,
) -> Entry {
    if !dir.exists() {
        return Entry::Skip;
    }
    let exit_absent = match dir.exit_path().try_exists() {
        Ok(true) => return Entry::Skip,
        Ok(false) => true,
        Err(_) => false,
    };
    let Ok(Some(spec)) = dir.spec() else { return Entry::Skip };
    if spec.wall == WallMode::None {
        return if host && supervised_by(dir, pid, boot, probe) {
            Entry::Unwalled((spec.owner, spec.id))
        } else {
            Entry::Skip
        };
    }
    let Some(peer) = walled.filter(|_| exit_absent) else { return Entry::Skip };
    match check_walled_job(dir, boot, peer, probe) {
        WalledJob::Skip => Entry::Skip,
        WalledJob::Pending => Entry::WalledPending,
        WalledJob::Match => Entry::WalledMatch((spec.owner, spec.id)),
    }
}

fn check_walled_job(dir: &JobDir, boot: &str, peer: &WalledPeer, probe: &impl Probe) -> WalledJob {
    // Only a locked job with a live current-boot supervisor may match or wait for run metadata.
    if !probe.lock_held(dir) {
        return WalledJob::Skip;
    }
    let Ok(Some(claim)) = dir.claim() else { return WalledJob::Skip };
    if !live_supervisor(&claim, boot, probe) {
        return WalledJob::Skip;
    }
    match dir.run() {
        Ok(None) => WalledJob::Pending,
        Err(_) => WalledJob::Skip,
        Ok(Some(run)) if live_wall(&run, peer, probe) => WalledJob::Match,
        Ok(Some(_)) => WalledJob::Skip,
    }
}

fn live_supervisor(claim: &Claim, boot: &str, probe: &impl Probe) -> bool {
    claim.boot_id == boot
        && claim.pid > 0
        && claim.start_time > 0
        && probe.proc_stat(claim.pid).is_some_and(|s| s.is_alive() && s.start_time == claim.start_time)
}

fn live_wall(run: &RunInfo, peer: &WalledPeer, probe: &impl Probe) -> bool {
    !run.pidns.is_empty()
        && run.pidns == peer.pidns
        && run.init_pid > 0
        && run.init_start > 0
        && probe.proc_stat(run.init_pid).is_some_and(|s| s.is_alive() && s.start_time == run.init_start)
        && probe.pidns(run.init_pid).as_deref() == Some(run.pidns.as_str())
}

// The supervisor claims before it starts the job's process, as its parent: the claim names an unwalled
// job's processes from their first instant. Its pid counts only while its start time and boot match.
fn supervised_by(dir: &JobDir, pid: i32, boot: &str, probe: &impl Probe) -> bool {
    let Ok(Some(claim)) = dir.claim() else { return false };
    claim.boot_id == boot
        && probe.start_time(claim.pid) == Some(claim.start_time)
        && probe.descends_from(pid, claim.pid)
}

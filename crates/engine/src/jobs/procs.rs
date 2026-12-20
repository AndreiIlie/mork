//! A job's processes, seen from outside through `/proc` (1.4.4).

use std::fs;
use std::io;
use std::time::Duration;

use crate::clock;

/// Single-read snapshot of `/proc/<pid>/stat` fields needed to verify process liveness.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProcStat {
    pub state: char,
    pub ppid: i32,
    pub start_time: u64,
}

impl ProcStat {
    /// Whether the process has not exited (excludes zombie and dead states).
    pub fn is_alive(self) -> bool {
        !matches!(self.state, 'Z' | 'X' | 'x')
    }
}

/// Reads `/proc/<pid>/stat` once and returns its state, parent pid, and start time.
pub fn stat(pid: i32) -> Option<ProcStat> {
    if pid <= 0 {
        return None;
    }
    let raw = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    parse_stat(&raw)
}

fn parse_stat(raw: &str) -> Option<ProcStat> {
    let (_, rest) = raw.rsplit_once(')')?;
    let mut fields = rest.split_whitespace();
    let mut state_chars = fields.next()?.chars();
    let state = state_chars.next()?;
    if state_chars.next().is_some() {
        return None;
    }
    let ppid = fields.next()?.parse().ok()?;
    // Field 22 (`starttime`) is 18 fields after field 4 (`ppid`), so skip 17.
    let start_time = fields.nth(17)?.parse().ok()?;
    Some(ProcStat { state, ppid, start_time })
}

/// A process's start time, in clock ticks since boot (`/proc/<pid>/stat`, field 22).
pub fn start_time(pid: i32) -> Option<u64> {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let (_, rest) = stat.rsplit_once(')')?;
    rest.split_whitespace().nth(19)?.parse().ok()
}

/// A process's pid namespace (`pid:[…]`).
pub fn pidns(pid: i32) -> Option<String> {
    fs::read_link(format!("/proc/{pid}/ns/pid")).ok().map(|p| p.to_string_lossy().into_owned())
}

pub fn boot_id() -> String {
    fs::read_to_string("/proc/sys/kernel/random/boot_id").map(|s| s.trim().to_owned()).unwrap_or_default()
}

pub fn all_pids() -> Vec<i32> {
    let Ok(rd) = fs::read_dir("/proc") else { return Vec::new() };
    rd.filter_map(|e| e.ok()?.file_name().to_str()?.parse().ok()).collect()
}

/// The processes in a pid namespace; none for an empty one.
pub fn in_namespace(ns: &str) -> Vec<i32> {
    if ns.is_empty() {
        return Vec::new();
    }
    all_pids().into_iter().filter(|&p| pidns(p).as_deref() == Some(ns)).collect()
}

pub fn environ_var(pid: i32, key: &str) -> Option<String> {
    let raw = fs::read(format!("/proc/{pid}/environ")).ok()?;
    let prefix = format!("{key}=");
    raw.split(|&b| b == 0)
        .filter_map(|kv| std::str::from_utf8(kv).ok())
        .find_map(|kv| kv.strip_prefix(&prefix).map(str::to_owned))
}

fn ppid(pid: i32) -> Option<i32> {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let (_, rest) = stat.rsplit_once(')')?;
    rest.split_whitespace().nth(1)?.parse().ok()
}

/// Whether `pid` is `ancestor` or one of its descendants, by its parents' chain.
pub fn descends_from(pid: i32, ancestor: i32) -> bool {
    let mut p = pid;
    // A chain this long is no job's: give up rather than walk a cycle.
    for _ in 0..256 {
        if p == ancestor {
            return true;
        }
        match ppid(p) {
            Some(parent) if parent > 0 && parent != p => p = parent,
            _ => return false,
        }
    }
    false
}

pub fn pgid(pid: i32) -> Option<i32> {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let (_, rest) = stat.rsplit_once(')')?;
    rest.split_whitespace().nth(2)?.parse().ok()
}

/// Whether a process is a zombie (exited, not yet reaped).
pub fn is_zombie(pid: i32) -> bool {
    fs::read_to_string(format!("/proc/{pid}/stat"))
        .ok()
        .and_then(|s| s.rsplit_once(')').map(|(_, r)| r.trim_start().starts_with('Z')))
        .unwrap_or(false)
}

/// Unwalled, a job's processes: its process group, every process whose environment carries its
/// `MORK_JOB` (1.4.4.1), and, asked by its supervisor (`sup`), every descendant it adopted.
pub fn unwalled(pgid_of_job: Option<i32>, job: &str, sup: Option<i32>) -> Vec<i32> {
    let me = std::process::id().cast_signed();
    all_pids()
        .into_iter()
        .filter(|&p| p != me && !is_zombie(p))
        .filter(|&p| {
            (pgid_of_job.is_some() && pgid(p) == pgid_of_job)
                || environ_var(p, "MORK_JOB").as_deref() == Some(job)
                || sup.is_some_and(|s| descends_from(p, s))
        })
        .collect()
}

/// Sends a signal to each pid, ignoring the ones already gone.
pub fn signal_all(pids: &[i32], sig: i32) {
    for &p in pids {
        let _ = mork_sys::kill(p, sig);
    }
}

/// Waits, in real time, until `alive()` is empty or `limit` passes; returns what is left.
pub fn wait_until_gone(limit: Duration, alive: impl Fn() -> Vec<i32>) -> Vec<i32> {
    let start = clock::instant();
    loop {
        let left = alive();
        if left.is_empty() || clock::elapsed(start) >= limit {
            return left;
        }
        clock::sleep(Duration::from_millis(50));
    }
}

/// SIGTERM to all of a wall's processes but its init, waiting for none.
pub fn term_walled(ns: &str, init: i32) {
    if ns.is_empty() || pidns(std::process::id().cast_signed()).as_deref() == Some(ns) {
        return;
    }
    let others: Vec<i32> = in_namespace(ns).into_iter().filter(|&p| p != init && !is_zombie(p)).collect();
    signal_all(&others, libc_sig::TERM);
}

/// Ends a walled job (1.4.4.2): SIGTERM to all but the init; after 5 s, SIGKILL to the init;
/// then up to 10 s for none to remain. Returns those that wouldn't go.
pub fn end_walled(ns: &str, init: i32) -> Vec<i32> {
    // Never the empty namespace, nor the caller's own: that is everyone's, not a wall's.
    if ns.is_empty() || pidns(std::process::id().cast_signed()).as_deref() == Some(ns) {
        return Vec::new();
    }
    let others = || -> Vec<i32> { in_namespace(ns).into_iter().filter(|&p| p != init && !is_zombie(p)).collect() };
    signal_all(&others(), libc_sig::TERM);
    let _ = wait_until_gone(Duration::from_secs(5), others);
    let _ = mork_sys::kill(init, libc_sig::KILL);
    wait_until_gone(Duration::from_secs(10), || in_namespace(ns).into_iter().filter(|&p| !is_zombie(p)).collect())
}

/// Ends an unwalled job: SIGTERM to its processes, after 5 s SIGKILL to what is left.
pub fn end_unwalled(pgid_of_job: Option<i32>, job: &str, sup: Option<i32>) -> Vec<i32> {
    signal_all(&unwalled(pgid_of_job, job, sup), libc_sig::TERM);
    let left = wait_until_gone(Duration::from_secs(5), || unwalled(pgid_of_job, job, sup));
    signal_all(&left, libc_sig::KILL);
    wait_until_gone(Duration::from_secs(10), || unwalled(pgid_of_job, job, sup))
}

/// Signal numbers, without a libc dependency in this crate.
pub mod libc_sig {
    pub const TERM: i32 = 15;
    pub const KILL: i32 = 9;
    pub const HUP: i32 = 1;
}

pub fn ctx(e: io::Error, what: &str) -> io::Error {
    io::Error::new(e.kind(), format!("{what}: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stat_line(pid: i32, comm: &str, state: &str, ppid: i32, start_time: u64) -> String {
        format!(
            "{pid} ({comm}) {state} {ppid} 10 10 0 -1 4194304 1 0 0 0 0 0 0 0 20 0 1 0 {start_time} 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 17 0 0 0 0 0 0"
        )
    }

    #[test]
    fn parse_stat_handles_normal_and_tricky_comm_names() {
        let normal = parse_stat(&stat_line(42, "worker", "S", 7, 123456)).unwrap();
        assert_eq!(normal, ProcStat { state: 'S', ppid: 7, start_time: 123456 });
        assert!(normal.is_alive());

        let tricky = parse_stat(&stat_line(99, "odd (name) with ) spaces", "R", 12, 987654)).unwrap();
        assert_eq!(tricky, ProcStat { state: 'R', ppid: 12, start_time: 987654 });
        assert!(tricky.is_alive());
    }

    #[test]
    fn parse_stat_marks_zombie_and_dead_states_not_alive() {
        for state in ["Z", "X", "x"] {
            let parsed = parse_stat(&stat_line(50, "gone", state, 1, 555)).unwrap();
            assert!(!parsed.is_alive(), "state {state} must not be alive");
        }
    }

    #[test]
    fn parse_stat_rejects_malformed_lines_and_stat_rejects_non_positive_pids() {
        assert!(parse_stat("").is_none());
        assert!(parse_stat("42 no-parens S 1 0 0").is_none());
        assert!(parse_stat(&stat_line(42, "bad-state", "RS", 1, 100)).is_none());
        assert!(parse_stat("42 (short) S 1 2 3").is_none());
        assert!(stat(0).is_none());
        assert!(stat(-1).is_none());
    }

    #[test]
    fn stat_matches_live_self_process_start_time() {
        let me = mork_sys::getpid();
        let snapshot = stat(me).unwrap();
        assert!(snapshot.is_alive());
        assert_eq!(Some(snapshot.start_time), start_time(me));
        assert!(snapshot.start_time > 0);
    }
}

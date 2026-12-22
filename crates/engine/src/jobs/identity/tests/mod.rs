use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use mork_types::job::{Claim, ExitRecord, JOB_FORMAT, JobKind, JobSpec, Launch, RunInfo, WallMode};
use mork_types::{AgentKey, JobId};

use super::*;
use crate::files;

static SEQ: AtomicU64 = AtomicU64::new(1);

const HOST_PID: i32 = 100;
const HOST_NS: &str = "pid:[4026531836]";
const WALL_NS: &str = "pid:[4026532200]";
const OTHER_NS: &str = "pid:[4026532299]";
const CUR_BOOT: &str = "boot-current-1111";
const PREV_BOOT: &str = "boot-previous-0000";

const PEER_PID: i32 = 4001;
const PEER_START: u64 = 9001;
const SUP_PID: i32 = 2001;
const SUP_START: u64 = 5001;
const INIT_PID: i32 = 3001;
const INIT_START: u64 = 6001;

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(tag: &str) -> Self {
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("mork-id-{tag}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

struct FakeProc {
    stat: ProcStat,
    pidns: Option<String>,
}

type PauseHook = Box<dyn FnMut(usize, &mut FakeState)>;

struct FakeState {
    self_pid: i32,
    boot_id: String,
    procs: HashMap<i32, FakeProc>,
    descends: HashSet<(i32, i32)>,
    entries: Option<Vec<PathBuf>>,
    waited: Duration,
    sleeps: usize,
}

struct FakeProbe {
    state: FakeState,
    on_pause: Option<PauseHook>,
}

impl FakeProbe {
    fn new() -> Self {
        let mut procs = HashMap::new();
        procs.insert(
            HOST_PID,
            FakeProc { stat: ProcStat { state: 'S', ppid: 1, start_time: 10 }, pidns: Some(HOST_NS.into()) },
        );
        procs.insert(
            PEER_PID,
            FakeProc {
                stat: ProcStat { state: 'S', ppid: INIT_PID, start_time: PEER_START },
                pidns: Some(WALL_NS.into()),
            },
        );
        procs.insert(
            SUP_PID,
            FakeProc { stat: ProcStat { state: 'S', ppid: 1, start_time: SUP_START }, pidns: Some(HOST_NS.into()) },
        );
        procs.insert(
            INIT_PID,
            FakeProc {
                stat: ProcStat { state: 'S', ppid: SUP_PID, start_time: INIT_START },
                pidns: Some(WALL_NS.into()),
            },
        );
        Self {
            state: FakeState {
                self_pid: HOST_PID,
                boot_id: CUR_BOOT.into(),
                procs,
                descends: HashSet::new(),
                entries: None,
                waited: Duration::ZERO,
                sleeps: 0,
            },
            on_pause: None,
        }
    }

    fn set_proc(&mut self, pid: i32, state: char, ppid: i32, start_time: u64, pidns: Option<&str>) {
        self.state
            .procs
            .insert(pid, FakeProc { stat: ProcStat { state, ppid, start_time }, pidns: pidns.map(str::to_owned) });
    }

    fn remove_proc(&mut self, pid: i32) {
        self.state.procs.remove(&pid);
    }
}

impl Probe for FakeProbe {
    fn self_pid(&self) -> i32 {
        self.state.self_pid
    }

    fn boot_id(&self) -> String {
        self.state.boot_id.clone()
    }

    fn pidns(&self, pid: i32) -> Option<String> {
        self.state.procs.get(&pid)?.pidns.clone()
    }

    fn proc_stat(&self, pid: i32) -> Option<ProcStat> {
        if pid <= 0 {
            return None;
        }
        self.state.procs.get(&pid).map(|p| p.stat)
    }

    fn start_time(&self, pid: i32) -> Option<u64> {
        self.proc_stat(pid).map(|s| s.start_time)
    }

    fn descends_from(&self, pid: i32, ancestor: i32) -> bool {
        self.state.descends.contains(&(pid, ancestor))
    }

    fn lock_held(&self, dir: &JobDir) -> bool {
        dir.lock_held()
    }

    fn entries(&self, jobs_dir: &Path) -> Option<Vec<PathBuf>> {
        if let Some(entries) = &self.state.entries {
            return Some(entries.clone());
        }
        std::fs::read_dir(jobs_dir).ok().map(|rd| rd.flatten().map(|e| e.path()).collect())
    }

    fn timed_out(&self, limit: Duration) -> bool {
        self.state.waited > limit
    }

    fn pause(&mut self, step: Duration) {
        self.state.sleeps += 1;
        self.state.waited += step;
        if let Some(hook) = self.on_pause.as_mut() {
            hook(self.state.sleeps, &mut self.state);
        }
    }
}

fn spec_for(id: &str, owner: &str, wall: WallMode) -> JobSpec {
    JobSpec {
        format: JOB_FORMAT,
        id: JobId::new(id),
        kind: JobKind::Turn,
        owner: AgentKey::new(owner),
        argv: vec!["agent".into()],
        cwd: "/work/demo".into(),
        host_cwd: None,
        mounts: Vec::new(),
        env: BTreeMap::new(),
        ports: None,
        net: None,
        wall,
        mork_bin: "/usr/bin/mork".into(),
        bwrap: "/usr/bin/bwrap".into(),
        created_ms: 1,
        launch: Launch::Plain,
        live: None,
    }
}

fn make_job_dir(root: &Path, id: &str, owner: &str, wall: WallMode) -> JobDir {
    let dir = JobDir::new(root.join(id));
    std::fs::create_dir_all(&dir.dir).unwrap();
    files::write_json(&dir.spec_path(), &spec_for(id, owner, wall)).unwrap();
    dir
}

fn lock_job(dir: &JobDir) -> File {
    let file = OpenOptions::new().create(true).truncate(false).read(true).write(true).open(dir.lock()).unwrap();
    assert!(mork_sys::try_lock_exclusive(&file).unwrap());
    file
}

fn write_claim(dir: &JobDir, pid: i32, start_time: u64, boot_id: &str) {
    let claim = Claim { pid, start_time, boot_id: boot_id.into() };
    files::write_json(&dir.claim_path(), &claim).unwrap();
}

fn write_run(dir: &JobDir, init_pid: i32, init_start: u64, pidns: &str) {
    let run = RunInfo {
        bwrap_pid: init_pid.saturating_sub(1),
        bwrap_start: init_start.saturating_sub(1),
        init_pid,
        init_start,
        pidns: pidns.into(),
        pgid: None,
    };
    files::write_json(&dir.run_path(), &run).unwrap();
}

fn write_exit(dir: &JobDir) {
    let exit = ExitRecord { code: Some(0), signal: None, ended_ms: 2, stopped: false, left: Vec::new(), error: None };
    files::write_json(&dir.exit_path(), &exit).unwrap();
}

fn plant_valid_walled(root: &Path, id: &str, owner: &str) -> (JobDir, File) {
    let dir = make_job_dir(root, id, owner, WallMode::Full);
    let lock = lock_job(&dir);
    write_claim(&dir, SUP_PID, SUP_START, CUR_BOOT);
    write_run(&dir, INIT_PID, INIT_START, WALL_NS);
    (dir, lock)
}

#[test]
fn previous_boot_stale_record_is_rejected_even_with_matching_namespace_and_pids() {
    let tmp = TempDir::new("prev-boot");
    let stale = make_job_dir(tmp.path(), "job-old", "alpha/builder", WallMode::Full);
    write_claim(&stale, SUP_PID, SUP_START, PREV_BOOT);
    write_run(&stale, INIT_PID, INIT_START, WALL_NS);

    let mut probe = FakeProbe::new();
    assert_eq!(of_peer_with(tmp.path(), PEER_PID, &mut probe), None);
    assert_eq!(probe.state.sleeps, 0);

    // Even if a lock were held, a previous boot id must still fail closed.
    let _lock = lock_job(&stale);
    let mut probe = FakeProbe::new();
    assert_eq!(of_peer_with(tmp.path(), PEER_PID, &mut probe), None);
    assert_eq!(probe.state.sleeps, 0);
}

#[test]
fn stale_and_valid_jobs_resolve_current_owner_in_both_directory_orders() {
    let tmp = TempDir::new("order");
    let stale = make_job_dir(tmp.path(), "job-01-stale", "alpha/builder", WallMode::Full);
    write_claim(&stale, SUP_PID, SUP_START, PREV_BOOT);
    write_run(&stale, INIT_PID, INIT_START, WALL_NS);

    let (valid, _lock) = plant_valid_walled(tmp.path(), "job-02-live", "beta/foreman");
    let expected = Some((AgentKey::new("beta/foreman"), JobId::new("job-02-live")));

    for order in [vec![stale.dir.clone(), valid.dir.clone()], vec![valid.dir.clone(), stale.dir.clone()]] {
        let mut probe = FakeProbe::new();
        probe.state.entries = Some(order);
        assert_eq!(of_peer_with(tmp.path(), PEER_PID, &mut probe), expected);
        assert_eq!(probe.state.sleeps, 0);
    }
}

#[test]
fn without_a_valid_match_identity_is_denied() {
    let tmp = TempDir::new("empty");
    let mut probe = FakeProbe::new();
    assert_eq!(of_peer_with(tmp.path(), PEER_PID, &mut probe), None);
    assert_eq!(probe.state.sleeps, 0);
}

#[test]
fn same_boot_stale_or_reused_supervisor_and_exited_jobs_are_rejected() {
    // Baseline: live valid job matches.
    {
        let tmp = TempDir::new("sup-baseline");
        let (_dir, _lock) = plant_valid_walled(tmp.path(), "job-live", "beta/foreman");
        let mut probe = FakeProbe::new();
        assert_eq!(
            of_peer_with(tmp.path(), PEER_PID, &mut probe),
            Some((AgentKey::new("beta/foreman"), JobId::new("job-live")))
        );
    }

    // Dead supervisor (missing from /proc).
    {
        let tmp = TempDir::new("sup-dead");
        let (_dir, _lock) = plant_valid_walled(tmp.path(), "job-live", "beta/foreman");
        let mut probe = FakeProbe::new();
        probe.remove_proc(SUP_PID);
        assert_eq!(of_peer_with(tmp.path(), PEER_PID, &mut probe), None);
    }

    // Reused supervisor PID (different start_time).
    {
        let tmp = TempDir::new("sup-reused");
        let (_dir, _lock) = plant_valid_walled(tmp.path(), "job-live", "beta/foreman");
        let mut probe = FakeProbe::new();
        probe.set_proc(SUP_PID, 'S', 1, SUP_START + 99, Some(HOST_NS));
        assert_eq!(of_peer_with(tmp.path(), PEER_PID, &mut probe), None);
    }

    // Zombie or dead-state supervisor.
    for state in ['Z', 'X', 'x'] {
        let tmp = TempDir::new("sup-zombie");
        let (_dir, _lock) = plant_valid_walled(tmp.path(), "job-live", "beta/foreman");
        let mut probe = FakeProbe::new();
        probe.set_proc(SUP_PID, state, 1, SUP_START, Some(HOST_NS));
        assert_eq!(of_peer_with(tmp.path(), PEER_PID, &mut probe), None);
    }

    // Unlocked supervisor lock file (lock dropped).
    {
        let tmp = TempDir::new("sup-unlocked");
        let (_dir, lock) = plant_valid_walled(tmp.path(), "job-live", "beta/foreman");
        // Unlock explicitly so a descriptor copy (e.g. a parallel fork before exec) cannot keep the flock held.
        lock.unlock().unwrap();
        drop(lock);
        let mut probe = FakeProbe::new();
        assert_eq!(of_peer_with(tmp.path(), PEER_PID, &mut probe), None);
    }

    // exit.json present even if processes and lock are still live.
    {
        let tmp = TempDir::new("exit-present");
        let (dir, _lock) = plant_valid_walled(tmp.path(), "job-live", "beta/foreman");
        write_exit(&dir);
        let mut probe = FakeProbe::new();
        assert_eq!(of_peer_with(tmp.path(), PEER_PID, &mut probe), None);
    }
}

#[test]
fn same_boot_stale_or_reused_init_states_are_rejected() {
    // Dead init (missing from /proc).
    {
        let tmp = TempDir::new("init-dead");
        let (_dir, _lock) = plant_valid_walled(tmp.path(), "job-live", "beta/foreman");
        let mut probe = FakeProbe::new();
        probe.remove_proc(INIT_PID);
        assert_eq!(of_peer_with(tmp.path(), PEER_PID, &mut probe), None);
    }

    // Reused init PID (different start_time).
    {
        let tmp = TempDir::new("init-reused");
        let (_dir, _lock) = plant_valid_walled(tmp.path(), "job-live", "beta/foreman");
        let mut probe = FakeProbe::new();
        probe.set_proc(INIT_PID, 'S', SUP_PID, INIT_START + 42, Some(WALL_NS));
        assert_eq!(of_peer_with(tmp.path(), PEER_PID, &mut probe), None);
    }

    // Zombie or dead-state init.
    for state in ['Z', 'X', 'x'] {
        let tmp = TempDir::new("init-zombie");
        let (_dir, _lock) = plant_valid_walled(tmp.path(), "job-live", "beta/foreman");
        let mut probe = FakeProbe::new();
        probe.set_proc(INIT_PID, state, SUP_PID, INIT_START, Some(WALL_NS));
        assert_eq!(of_peer_with(tmp.path(), PEER_PID, &mut probe), None);
    }

    // Live init in a different pid namespace (namespace inode reused by another wall).
    {
        let tmp = TempDir::new("init-other-ns");
        let (_dir, _lock) = plant_valid_walled(tmp.path(), "job-live", "beta/foreman");
        let mut probe = FakeProbe::new();
        probe.set_proc(INIT_PID, 'S', SUP_PID, INIT_START, Some(OTHER_NS));
        assert_eq!(of_peer_with(tmp.path(), PEER_PID, &mut probe), None);
    }
}

#[test]
fn incomplete_corrupt_and_unreadable_evidence_fails_closed() {
    // Missing claim.json.
    {
        let tmp = TempDir::new("no-claim");
        let dir = make_job_dir(tmp.path(), "job-1", "beta/foreman", WallMode::Full);
        let _lock = lock_job(&dir);
        write_run(&dir, INIT_PID, INIT_START, WALL_NS);
        let mut probe = FakeProbe::new();
        assert_eq!(of_peer_with(tmp.path(), PEER_PID, &mut probe), None);
        assert_eq!(probe.state.sleeps, 0);
    }

    // Empty and corrupt claim.json.
    for raw in ["", "{not-json"] {
        let tmp = TempDir::new("bad-claim");
        let dir = make_job_dir(tmp.path(), "job-1", "beta/foreman", WallMode::Full);
        let _lock = lock_job(&dir);
        std::fs::write(dir.claim_path(), raw).unwrap();
        write_run(&dir, INIT_PID, INIT_START, WALL_NS);
        let mut probe = FakeProbe::new();
        assert_eq!(of_peer_with(tmp.path(), PEER_PID, &mut probe), None);
        assert_eq!(probe.state.sleeps, 0);
    }

    // Corrupt run.json must skip, never wait as pending.
    {
        let tmp = TempDir::new("bad-run");
        let dir = make_job_dir(tmp.path(), "job-1", "beta/foreman", WallMode::Full);
        let _lock = lock_job(&dir);
        write_claim(&dir, SUP_PID, SUP_START, CUR_BOOT);
        std::fs::write(dir.run_path(), "{corrupt").unwrap();
        let mut probe = FakeProbe::new();
        assert_eq!(of_peer_with(tmp.path(), PEER_PID, &mut probe), None);
        assert_eq!(probe.state.sleeps, 0);
    }

    // Empty boot_id must not match even an empty claim.boot_id.
    {
        let tmp = TempDir::new("empty-boot");
        let dir = make_job_dir(tmp.path(), "job-1", "beta/foreman", WallMode::Full);
        let _lock = lock_job(&dir);
        write_claim(&dir, SUP_PID, SUP_START, "");
        write_run(&dir, INIT_PID, INIT_START, WALL_NS);
        let mut probe = FakeProbe::new();
        probe.state.boot_id.clear();
        assert_eq!(of_peer_with(tmp.path(), PEER_PID, &mut probe), None);
    }

    // Zero start times and non-positive PIDs fail closed.
    {
        let tmp = TempDir::new("zero-fields");
        let (dir, _lock) = plant_valid_walled(tmp.path(), "job-1", "beta/foreman");
        write_claim(&dir, SUP_PID, 0, CUR_BOOT);
        let mut probe = FakeProbe::new();
        probe.set_proc(SUP_PID, 'S', 1, 0, Some(HOST_NS));
        assert_eq!(of_peer_with(tmp.path(), PEER_PID, &mut probe), None);

        write_claim(&dir, SUP_PID, SUP_START, CUR_BOOT);
        write_run(&dir, INIT_PID, 0, WALL_NS);
        let mut probe = FakeProbe::new();
        probe.set_proc(INIT_PID, 'S', SUP_PID, 0, Some(WALL_NS));
        assert_eq!(of_peer_with(tmp.path(), PEER_PID, &mut probe), None);

        write_run(&dir, 0, INIT_START, WALL_NS);
        let mut probe = FakeProbe::new();
        assert_eq!(of_peer_with(tmp.path(), PEER_PID, &mut probe), None);

        write_run(&dir, INIT_PID, INIT_START, WALL_NS);
        let mut probe = FakeProbe::new();
        assert_eq!(of_peer_with(tmp.path(), 0, &mut probe), None);
        assert_eq!(of_peer_with(tmp.path(), -5, &mut probe), None);

        probe.set_proc(PEER_PID, 'S', INIT_PID, 0, Some(WALL_NS));
        assert_eq!(of_peer_with(tmp.path(), PEER_PID, &mut probe), None);
    }

    // Unreadable peer pidns, unreadable host pidns, peer in host pidns, or zombie peer.
    {
        let tmp = TempDir::new("peer-ns");
        let (_dir, _lock) = plant_valid_walled(tmp.path(), "job-1", "beta/foreman");

        let mut probe = FakeProbe::new();
        probe.set_proc(PEER_PID, 'S', INIT_PID, PEER_START, None);
        assert_eq!(of_peer_with(tmp.path(), PEER_PID, &mut probe), None);

        let mut probe = FakeProbe::new();
        probe.set_proc(HOST_PID, 'S', 1, 10, None);
        assert_eq!(of_peer_with(tmp.path(), PEER_PID, &mut probe), None);

        let mut probe = FakeProbe::new();
        probe.set_proc(PEER_PID, 'S', HOST_PID, PEER_START, Some(HOST_NS));
        assert_eq!(of_peer_with(tmp.path(), PEER_PID, &mut probe), None);

        let mut probe = FakeProbe::new();
        probe.set_proc(PEER_PID, 'Z', INIT_PID, PEER_START, Some(WALL_NS));
        assert_eq!(of_peer_with(tmp.path(), PEER_PID, &mut probe), None);
    }
}

#[test]
fn ambiguous_live_walled_matches_deny_immediately() {
    let tmp = TempDir::new("ambiguous");
    let (first, _lock_a) = plant_valid_walled(tmp.path(), "job-a", "alpha/builder");
    let second = make_job_dir(tmp.path(), "job-b", "beta/foreman", WallMode::Full);
    let _lock_b = lock_job(&second);
    let sup_b = SUP_PID + 10;
    let init_b = INIT_PID + 10;
    write_claim(&second, sup_b, SUP_START + 10, CUR_BOOT);
    write_run(&second, init_b, INIT_START + 10, WALL_NS);

    // An unrelated launching job must not convert ambiguity into a wait.
    let launching = make_job_dir(tmp.path(), "job-c", "gamma/researcher-1", WallMode::Full);
    let _lock_c = lock_job(&launching);
    let sup_c = SUP_PID + 20;
    write_claim(&launching, sup_c, SUP_START + 20, CUR_BOOT);

    for order in [
        vec![first.dir.clone(), second.dir.clone(), launching.dir.clone()],
        vec![launching.dir.clone(), second.dir.clone(), first.dir.clone()],
    ] {
        let mut probe = FakeProbe::new();
        probe.set_proc(sup_b, 'S', 1, SUP_START + 10, Some(HOST_NS));
        probe.set_proc(init_b, 'S', sup_b, INIT_START + 10, Some(WALL_NS));
        probe.set_proc(sup_c, 'S', 1, SUP_START + 20, Some(HOST_NS));
        probe.state.entries = Some(order);
        assert_eq!(of_peer_with(tmp.path(), PEER_PID, &mut probe), None);
        assert_eq!(probe.state.sleeps, 0);
    }
}

#[test]
fn live_launch_waits_for_run_metadata_and_stale_folders_do_not_stall() {
    // Valid live launch without run.json waits and resolves once run.json lands.
    {
        let tmp = TempDir::new("launch-wait");
        let dir = make_job_dir(tmp.path(), "job-launch", "beta/foreman", WallMode::Full);
        let _lock = lock_job(&dir);
        write_claim(&dir, SUP_PID, SUP_START, CUR_BOOT);

        let run_dir = dir.clone();
        let mut probe = FakeProbe::new();
        probe.on_pause = Some(Box::new(move |tick, _| {
            if tick == 2 {
                write_run(&run_dir, INIT_PID, INIT_START, WALL_NS);
            }
        }));
        assert_eq!(
            of_peer_with(tmp.path(), PEER_PID, &mut probe),
            Some((AgentKey::new("beta/foreman"), JobId::new("job-launch")))
        );
        assert_eq!(probe.state.sleeps, 2);
    }

    // Peer exiting or being reused mid-wait terminates the wait without matching.
    {
        let tmp = TempDir::new("launch-peer-reused");
        let dir = make_job_dir(tmp.path(), "job-launch", "beta/foreman", WallMode::Full);
        let _lock = lock_job(&dir);
        write_claim(&dir, SUP_PID, SUP_START, CUR_BOOT);

        let run_dir = dir.clone();
        let mut probe = FakeProbe::new();
        probe.on_pause = Some(Box::new(move |tick, state| {
            if tick == 1 {
                state.procs.insert(
                    PEER_PID,
                    FakeProc {
                        stat: ProcStat { state: 'S', ppid: INIT_PID, start_time: PEER_START + 500 },
                        pidns: Some(WALL_NS.into()),
                    },
                );
                write_run(&run_dir, INIT_PID, INIT_START, WALL_NS);
            }
        }));
        assert_eq!(of_peer_with(tmp.path(), PEER_PID, &mut probe), None);
        assert_eq!(probe.state.sleeps, 1);
    }

    // Launch wait times out after 5 s if run.json never appears.
    {
        let tmp = TempDir::new("launch-timeout");
        let dir = make_job_dir(tmp.path(), "job-launch", "beta/foreman", WallMode::Full);
        let _lock = lock_job(&dir);
        write_claim(&dir, SUP_PID, SUP_START, CUR_BOOT);
        let mut probe = FakeProbe::new();
        assert_eq!(of_peer_with(tmp.path(), PEER_PID, &mut probe), None);
        assert!(probe.state.waited > WAIT_LIMIT);
    }

    // Stale/stopped folder without run.json (unlocked or empty claim) denies immediately without waiting.
    {
        let tmp = TempDir::new("stopped-no-run");
        let stopped = make_job_dir(tmp.path(), "job-stopped", "alpha/builder", WallMode::Full);
        std::fs::write(stopped.claim_path(), "").unwrap();
        let prev = make_job_dir(tmp.path(), "job-prev", "gamma/builder", WallMode::Full);
        write_claim(&prev, SUP_PID, SUP_START, PREV_BOOT);
        let mut probe = FakeProbe::new();
        assert_eq!(of_peer_with(tmp.path(), PEER_PID, &mut probe), None);
        assert_eq!(probe.state.sleeps, 0);
    }

    // A live matching job resolves immediately even alongside an unrelated launching job.
    {
        let tmp = TempDir::new("match-with-unrelated-launch");
        let launching = make_job_dir(tmp.path(), "job-01-launch", "alpha/builder", WallMode::Full);
        let _lock_l = lock_job(&launching);
        let sup_l = SUP_PID + 30;
        write_claim(&launching, sup_l, SUP_START + 30, CUR_BOOT);
        let (valid, _lock_v) = plant_valid_walled(tmp.path(), "job-02-live", "beta/foreman");
        let expected = Some((AgentKey::new("beta/foreman"), JobId::new("job-02-live")));

        for order in [vec![launching.dir.clone(), valid.dir.clone()], vec![valid.dir.clone(), launching.dir.clone()]] {
            let mut probe = FakeProbe::new();
            probe.set_proc(sup_l, 'S', 1, SUP_START + 30, Some(HOST_NS));
            probe.state.entries = Some(order);
            assert_eq!(of_peer_with(tmp.path(), PEER_PID, &mut probe), expected);
            assert_eq!(probe.state.sleeps, 0);
        }
    }
}

#[test]
fn reload_identifies_live_walled_job_from_persisted_records_alone() {
    let tmp = TempDir::new("reload");
    // Previous-boot stale folder without exit.json.
    let old_boot = make_job_dir(tmp.path(), "job-01-old-boot", "alpha/builder", WallMode::Full);
    write_claim(&old_boot, 1200, 100, PREV_BOOT);
    write_run(&old_boot, 1201, 101, WALL_NS);

    // Same-boot cut folder whose supervisor died (unlocked, dead process), no exit.json.
    let cut = make_job_dir(tmp.path(), "job-02-cut", "gamma/builder", WallMode::Full);
    write_claim(&cut, 1300, 200, CUR_BOOT);
    write_run(&cut, 1301, 201, WALL_NS);

    // Live job persisted on disk with real exclusive flock held by its supervisor.
    let (_live, live_lock) = plant_valid_walled(tmp.path(), "job-03-live", "beta/foreman");

    // Simulate a fresh engine after reload: read directly from disk entries with no prior memory.
    let mut after_reload = FakeProbe::new();
    assert_eq!(
        of_peer_with(tmp.path(), PEER_PID, &mut after_reload),
        Some((AgentKey::new("beta/foreman"), JobId::new("job-03-live")))
    );
    assert_eq!(after_reload.state.sleeps, 0);

    // Once the supervisor releases its flock, a fresh scan denies the stale folder immediately.
    // Unlock explicitly so a descriptor copy (e.g. a parallel fork before exec) cannot keep the flock held.
    live_lock.unlock().unwrap();
    drop(live_lock);
    let mut after_exit = FakeProbe::new();
    assert_eq!(of_peer_with(tmp.path(), PEER_PID, &mut after_exit), None);
    assert_eq!(after_exit.state.sleeps, 0);
}

#[test]
fn unwalled_identity_is_preserved_on_both_sockets() {
    let tmp = TempDir::new("unwalled");
    let unwalled_peer = 5001;
    let unwalled_sup = 5000;
    let job = make_job_dir(tmp.path(), "job-unwalled", "delta/builder", WallMode::None);
    write_claim(&job, unwalled_sup, 7000, CUR_BOOT);

    // Also plant a launching walled job to prove host peers never stall on walled launches.
    let launching = make_job_dir(tmp.path(), "job-walled-launch", "alpha/builder", WallMode::Full);
    let _lock = lock_job(&launching);
    write_claim(&launching, SUP_PID, SUP_START, CUR_BOOT);

    let mut probe = FakeProbe::new();
    probe.set_proc(unwalled_sup, 'S', 1, 7000, Some(HOST_NS));
    probe.set_proc(unwalled_peer, 'S', unwalled_sup, 7001, Some(HOST_NS));
    probe.state.descends.insert((unwalled_peer, unwalled_sup));

    let expected = Some((AgentKey::new("delta/builder"), JobId::new("job-unwalled")));
    assert_eq!(of_unwalled_peer_with(tmp.path(), unwalled_peer, &probe), expected);
    assert_eq!(of_peer_with(tmp.path(), unwalled_peer, &mut probe), expected);
    assert_eq!(probe.state.sleeps, 0);

    // Host peer outside any unwalled job returns None immediately without waiting on walled launch.
    let stray_host_peer = 5002;
    probe.set_proc(stray_host_peer, 'S', 1, 7002, Some(HOST_NS));
    assert_eq!(of_unwalled_peer_with(tmp.path(), stray_host_peer, &probe), None);
    assert_eq!(of_peer_with(tmp.path(), stray_host_peer, &mut probe), None);
    assert_eq!(probe.state.sleeps, 0);

    // Walled peer never matches an unwalled job even if descends_from were true.
    probe.state.descends.insert((PEER_PID, unwalled_sup));
    assert_eq!(of_unwalled_peer_with(tmp.path(), PEER_PID, &probe), None);
}

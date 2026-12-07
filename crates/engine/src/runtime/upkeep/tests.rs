use std::fs::{self, File};
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use mork_core::agents::cache;
use mork_core::messages::places::Who;
use mork_core::post::new_agent;
use mork_core::state::Change;
use mork_types::action::{Action, ActionStatus, ActionWhat};
use mork_types::card::{Card, Mode, Stage};
use mork_types::config::{Cli, Effort};
use mork_types::door_call::{DoorCall, DoorState, Phase, Verdict};
use mork_types::door_plan::Session;
use mork_types::job::{JOB_FORMAT, JobKind, JobSpec, WallMode};
use mork_types::reply::Role;
use mork_types::state::{Choice, Retiring, Sender, Settlement};

use super::{ArtifactUsers, Home, State};
use crate::builds::{self, MANIFEST_FORMAT, Manifest};
use crate::door::call;
use crate::runtime::pump::job_of;
use crate::store::Store;

struct Fixture(Home);

impl Fixture {
    fn new() -> Self {
        let home = Home::new(std::env::temp_dir().join(format!("mork-upkeep-{}", crate::random::uuid().unwrap())));
        fs::create_dir(home.root()).unwrap();
        Self(home)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(self.0.root()).unwrap();
    }
}

fn dir(path: PathBuf) -> PathBuf {
    fs::create_dir_all(&path).unwrap();
    path
}

fn card(state: &mut State, id: &str, stage: Stage) {
    let mut c = Card::new(id.into(), "factory", id, Mode::Full, 1, 0);
    c.stage = stage;
    state.cards.insert(c.id.clone(), c);
}

fn spec(owner: &str) -> JobSpec {
    JobSpec {
        format: JOB_FORMAT,
        id: "turn-id".into(),
        kind: JobKind::Turn,
        owner: owner.into(),
        argv: vec![],
        cwd: "/work/factory".into(),
        host_cwd: None,
        mounts: vec![],
        env: Default::default(),
        ports: None,
        net: None,
        wall: WallMode::Full,
        mork_bin: "mork".into(),
        bwrap: String::new(),
        created_ms: 0,
        launch: Default::default(),
        live: None,
    }
}

#[test]
fn seat_sweep_reclaims_recent_orphans_and_protects_live_seats_and_unsettled_jobs() {
    let Fixture(ref home) = Fixture::new();
    let mut state = State::default();
    for (id, stage, retiring) in
        [("live", Stage::Build, false), ("retiring", Stage::Done, true), ("ended", Stage::Done, false)]
    {
        card(&mut state, id, stage);
        let who =
            Who { key: format!("{id}/builder").into(), seat: "builder".into(), role: Role::Builder, place: id.into() };
        let mut a = new_agent(&who);
        a.io = Some(id.into());
        a.retiring = retiring.then_some(Retiring { remove: false, asked: false, resumed: false });
        state.agents.insert(a.key.clone(), a);
        dir(home.seat_home(id));
        dir(home.seat_io(id));
    }
    let home_only = dir(home.seat_home("home-only"));
    let io_only = dir(home.seat_io("io-only"));
    let outside = dir(home.root().join("outside"));
    let sentinel = outside.join("keep");
    fs::write(&sentinel, "outside the sweep").unwrap();
    symlink(&outside, home_only.join("nested-link")).unwrap();
    let link = home.homes().join("top-level-link");
    symlink(&outside, &link).unwrap();

    let job_home = dir(home.seat_home("job-home"));
    let job_io = dir(home.seat_io("job-io"));
    let mut spec = spec("detached/builder");
    spec.env.insert("HOME".into(), job_home.to_str().unwrap().into());
    spec.env.insert("MORK_IO".into(), job_io.to_str().unwrap().into());
    let job = job_of(spec, String::new(), Default::default());
    state.jobs.insert(job.id.clone(), job);
    ArtifactUsers::new(home, &state).prune_seats(home);

    assert!(!home_only.exists());
    assert!(!io_only.exists());
    assert!(!home.seat_home("ended").exists());
    assert!(!home.seat_io("ended").exists());
    for id in ["live", "retiring"] {
        assert!(home.seat_home(id).is_dir());
        assert!(home.seat_io(id).is_dir());
    }
    assert!(job_home.is_dir());
    assert!(job_io.is_dir());
    assert!(sentinel.is_file());
    assert!(link.is_symlink());

    state.jobs.values_mut().next().unwrap().settled = Some(Settlement::Applied);
    ArtifactUsers::new(home, &state).prune_seats(home);
    assert!(!job_home.exists());
    assert!(!job_io.exists());
}

#[test]
fn seat_sweep_keeps_warm_completed_review_seats_even_after_restart() {
    let Fixture(ref home) = Fixture::new();
    let now = 2 * cache::CLAUDE_MS;
    let config = crate::config::parse("[mork]\n[git]\nauthor='Example'").unwrap();
    let mut store = Store::open(&home.state_db(), "test").unwrap();
    let mut changes = Vec::new();
    for (id, mode, role, cli, started) in [
        ("warm-foreman", Mode::Review, Role::Foreman, Cli::Claude, true),
        ("warm-reviewer", Mode::Review, Role::Reviewer, Cli::Claude, true),
        ("cold-reviewer", Mode::Review, Role::Reviewer, Cli::Codex, true),
        ("unstarted", Mode::Review, Role::Foreman, Cli::Claude, false),
        ("warm-report", Mode::Report, Role::Foreman, Cli::Claude, true),
    ] {
        let mut c = Card::new(id.into(), "factory", id, mode, 1, 0);
        c.stage = Stage::Done;
        changes.push(Change::PutCard(Box::new(c)));
        let name = if role == Role::Reviewer { "reviewer-1" } else { "foreman" };
        let who = Who { key: format!("{id}/{name}").into(), seat: name.into(), role, place: id.into() };
        let mut seat = new_agent(&who);
        seat.session = Some(id.into());
        seat.session_started = started;
        seat.last_turn_ms = Some(now - cache::CODEX_MS);
        seat.choice = Some(Choice { cli, account: None, model: "test".into(), effort: Effort::Low, by: "test".into() });
        seat.io = Some(id.into());
        changes.push(Change::PutAgent(seat));
    }
    store.commit(&changes, &[], now).unwrap();
    let mut loaded = State::default();
    loaded.commit(&changes);
    let restarted = store.load().unwrap();
    assert!(restarted.agents.is_empty());
    assert!(restarted.unloaded.cards.contains_key("warm-reviewer"));

    for state in [&loaded, &restarted] {
        for id in ["warm-foreman", "warm-reviewer", "cold-reviewer", "unstarted", "warm-report"] {
            dir(home.seat_home(id));
            dir(home.seat_io(id));
        }
        let mut users = ArtifactUsers::new(home, state);
        users.keep_warm_review_seats(home, &store, &config, now).unwrap();
        users.prune_seats(home);
        for (id, kept) in [
            ("warm-foreman", true),
            ("warm-reviewer", true),
            ("cold-reviewer", false),
            ("unstarted", false),
            ("warm-report", false),
        ] {
            assert_eq!(home.seat_home(id).is_dir(), kept, "{id} home");
            assert_eq!(home.seat_io(id).is_dir(), kept, "{id} I/O");
        }
    }

    let mut users = ArtifactUsers::new(home, &restarted);
    let expiry = now - cache::CODEX_MS + cache::CLAUDE_MS;
    users.keep_warm_review_seats(home, &store, &config, expiry).unwrap();
    users.prune_seats(home);
    for id in ["warm-foreman", "warm-reviewer"] {
        assert!(!home.seat_home(id).exists());
        assert!(!home.seat_io(id).exists());
    }
}

fn action(id: &str, what: ActionWhat, status: ActionStatus) -> Action {
    Action {
        id: id.into(),
        key: what.key(),
        what,
        status,
        result: None,
        words: None,
        attempts: 1,
        created_ms: 0,
        done_ms: None,
        cancelled: false,
        door: None,
        unwritten: None,
        withdrawn: false,
    }
}

#[test]
fn card_sweep_uses_the_ended_index_and_preserves_jobs_proofs_and_cleanup() {
    let Fixture(ref home) = Fixture::new();
    let mut state = State::default();
    card(&mut state, "live", Stage::Brief);
    card(&mut state, "busy", Stage::Done);
    for id in ["orphan", "proofs", "held", "worker", "cwd"] {
        state.unloaded.cards.insert(id.into(), None);
    }
    for id in ["orphan", "proofs", "held", "worker", "busy", "live", "unknown", "cwd"] {
        dir(home.work().join(id));
        dir(home.plat(id).join("state"));
        dir(home.clones().join(id).join(".git"));
        fs::write(home.clones().join(id).join("source"), "file").unwrap();
    }
    fs::remove_file(home.clones().join("proofs/source")).unwrap();
    let proof = dir(home.clones().join("proofs/.git/mork/round-1")).join("one");
    fs::write(&proof, "saved proof").unwrap();
    fs::write(home.clones().join("proofs/.git/other"), "saved").unwrap();
    let held = action(
        "act-1",
        ActionWhat::RemoveClone { card: "held".into(), run: 1, keep_proofs: false },
        ActionStatus::Held,
    );
    state.actions.insert(held.id.clone(), held);
    let mut spec = spec("busy/builder");
    spec.host_cwd = Some(home.clones().join("cwd").display().to_string());
    let job = job_of(spec, String::new(), Default::default());
    state.jobs.insert(job.id.clone(), job);

    ArtifactUsers::new(home, &state).prune_cards(home, &state, |c| c.as_str() == "worker");
    assert!(!home.work().join("orphan").exists());
    assert!(!home.plat("orphan").exists());
    assert!(!home.work().join("proofs").exists());
    assert!(!home.clones().join("orphan").exists());
    assert!(proof.is_file());
    for id in ["busy", "live", "unknown", "cwd"] {
        assert!(home.work().join(id).exists(), "work disappeared for {id}");
        assert!(home.plat(id).exists(), "plat folder disappeared for {id}");
        assert!(home.clones().join(id).exists(), "clone disappeared for {id}");
    }
    assert!(home.clones().join("held").exists());
    assert!(home.clones().join("worker").exists());

    state.jobs.values_mut().next().unwrap().settled = Some(Settlement::Applied);
    ArtifactUsers::new(home, &state).prune_cards(home, &state, |_| false);
    assert!(!home.work().join("busy").exists());
    assert!(!home.plat("busy").exists());
    assert!(!home.clones().join("busy").exists());
    assert!(!home.clones().join("cwd").exists());
}

#[test]
fn empty_ended_clone_is_preserved() {
    let Fixture(ref home) = Fixture::new();
    let mut state = State::default();
    state.unloaded.cards.insert("empty".into(), None);
    let path = dir(home.clones().join("empty"));
    ArtifactUsers::new(home, &state).prune_cards(home, &state, |_| false);
    assert!(path.is_dir());
}

fn installed(home: &Home, name: &str, built_ms: i64) -> String {
    let commit = name.repeat(40);
    let folder = dir(home.builds().join(&commit));
    fs::write(folder.join("mork"), "binary").unwrap();
    let manifest = Manifest {
        format: MANIFEST_FORMAT,
        commit: commit.clone(),
        state_oldest: 0,
        state_newest: 0,
        protocol: 0,
        job_formats: vec![],
        reply_schemas: vec![],
        built_ms,
    };
    crate::files::write_json(&folder.join("manifest.json"), &manifest).unwrap();
    commit
}

#[test]
fn build_sweep_ranks_manifests_and_keeps_old_builds_while_needed() {
    let Fixture(ref home) = Fixture::new();
    let running = installed(home, "a", 1000);
    let pinned = installed(home, "b", 1001);
    let newest = installed(home, "c", 999);
    let second = installed(home, "d", 900);
    let reload = installed(home, "e", 10);
    let job_build = installed(home, "1", 5);
    let expired = installed(home, "f", 100);
    let incomplete = dir(home.builds().join("2".repeat(40)));
    dir(home.builds().join("src"));
    fs::write(home.pin(), &pinned).unwrap();
    let mut job = spec("busy/builder");
    job.mork_bin = builds::binary(home, &job_build).display().to_string();

    builds::prune(home, &running, Some(&reload), std::iter::once(&job));
    for commit in [&running, &pinned, &newest, &second, &reload, &job_build] {
        assert!(home.builds().join(commit).exists());
    }
    assert!(!home.builds().join(expired).exists());
    assert!(incomplete.exists());
    assert!(home.builds().join("src").exists());
    builds::prune(home, &running, None, std::iter::empty());
    assert!(!home.builds().join(reload).exists());
    assert!(!home.builds().join(job_build).exists());
}

fn door_action(id: &str, status: ActionStatus) -> Action {
    let call = DoorCall {
        from: Sender::Operator,
        place: "main".into(),
        card: None,
        turn: None,
        job: None,
        target: "local".into(),
        op: "sql.select".into(),
        params: "{}".into(),
        plan: String::new(),
        nonce: "test-nonce".into(),
    };
    action(id, ActionWhat::Door(Box::new(call)), status)
}

fn set_time(path: &Path, ms: u64) {
    File::open(path).unwrap().set_modified(UNIX_EPOCH + Duration::from_millis(ms)).unwrap();
}

#[test]
fn door_sweep_keeps_store_identity_and_active_and_recent_records() {
    let Fixture(ref home) = Fixture::new();
    let before = 86_400_000;
    let now = 4 * before as i64;
    let active = door_action("act-1", ActionStatus::Started);
    let mut recovering = door_action("act-2", ActionStatus::Done);
    recovering.door = Some(Box::new(DoorState {
        phase: Phase::Cleared,
        validator: Verdict { verdict: "allowed".into(), reason: String::new() },
        checker: None,
        ask: None,
        approval: None,
        check_cost: None,
        told: None,
        running: Some(Session { session: 1, limit_ms: 5, until_ms: now + 5 }),
    }));
    let receipts = dir(call::receipts(home));
    let copies = dir(home.door().join("files"));
    let store = receipts.join("store.id");
    fs::write(&store, "original store").unwrap();
    set_time(&store, before - 1);

    let mut records = Vec::new();
    for (id, ms, keep) in [
        ("act-1", before - 1, true),
        ("act-2", before - 1, true),
        ("act-3", before, true),
        ("act-10", before - 1, false),
    ] {
        let dir = dir(call::dir(home, id));
        set_time(&dir, ms);
        records.push((dir, keep));
        let copy = copies.join(format!("{id}-copy"));
        for path in [copy]
            .into_iter()
            .chain(["json", "received", "session"].map(|ext| receipts.join(format!("test-nonce-{id}.{ext}"))))
        {
            fs::write(&path, "record").unwrap();
            set_time(&path, ms);
            records.push((path, keep));
        }
    }
    call::prune(home, [&active, &recovering].into_iter(), now);
    for (path, keep) in records {
        assert_eq!(path.exists(), keep, "{}", path.display());
    }
    assert_eq!(fs::read_to_string(store).unwrap(), "original store");
}

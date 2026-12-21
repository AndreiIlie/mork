use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::os::unix::fs::MetadataExt;
use std::sync::mpsc;

use mork_core::decide::Decision;
use mork_core::messages::places::Who;
use mork_core::post::{Poster, new_agent};
use mork_core::state::Change;
use mork_core::views::conversation;
use mork_types::Command;
use mork_types::ask::{AskKind, Color};
use mork_types::card::{Card, Mode};
use mork_types::job::{Claim, ExitRecord, JOB_FORMAT, JobKind, JobSpec, Live, RunInfo, WallMode};
use mork_types::reply::Role;
use mork_types::state::{AgentStatus, JobStatus, MessageKind, Owed, Sender, Settlement};
use mork_types::work::Purpose;
use serde_json::{Value, json};

use crate::cli::live::Delivery;
use crate::jobs::context::Context;
use crate::jobs::folder::{self, JobDir, NewFolder};
use crate::paths::Home;
use crate::runtime::{Engine, Options, Phase, pump, startup::Kept};
use crate::sockets::Shared;
use crate::store::Store;
use crate::{clock, files};

const JOB: &str = "20261014-163012-main-echo-0001";
const AGENT: &str = "main/echo";
const PROMPT: &str = "Read the saved request.";

struct Fixture {
    home: Home,
    dir: JobDir,
    who: Who,
}

impl Fixture {
    fn new() -> Self {
        let home = Home::new(std::env::temp_dir().join(format!("mork-replay-{}", crate::random::uuid().unwrap())));
        fs::create_dir(home.root()).unwrap();
        let who = Who { key: AGENT.into(), seat: "echo".into(), role: Role::Echo, place: "main".into() };
        let spec = JobSpec {
            format: JOB_FORMAT,
            id: JOB.into(),
            kind: JobKind::Turn,
            owner: who.key.clone(),
            argv: vec!["codex".into(), "app-server".into()],
            cwd: home.root().display().to_string(),
            host_cwd: None,
            mounts: vec![],
            env: Default::default(),
            ports: None,
            net: None,
            wall: WallMode::Full,
            mork_bin: "mork".into(),
            bwrap: "/usr/bin/bwrap".into(),
            created_ms: 1,
            launch: Default::default(),
            live: Some(Live::Codex { thread: None, images: vec![], model: None, effort: None }),
        };
        let dir =
            folder::write(&home.jobs(), &NewFolder { spec: &spec, stdin: PROMPT.as_bytes(), io_files: &[] }).unwrap();
        let mut job = pump::job_of(spec, PROMPT.into(), Default::default());
        job.opening = true;
        let mut agent = new_agent(&who);
        agent.status = AgentStatus::Working { job: job.id.clone() };
        let mut seed = Decision::default();
        seed.journal("job.intent", None, json!({"job": JOB, "agent": AGENT}));
        seed.changes = vec![Change::PutAgent(agent), Change::PutJob(Box::new(job))];
        Store::open(&home.state_db(), "test").unwrap().commit(&seed.changes, &seed.journal, 1).unwrap();

        files::write_json(&dir.claim_path(), &Claim { pid: i32::MAX, start_time: 1, boot_id: "fixture".into() })
            .unwrap();
        // The synthetic wall has no live init, including when recovery checks a cut turn for leftovers.
        let run = RunInfo {
            bwrap_pid: i32::MAX,
            bwrap_start: 1,
            init_pid: i32::MAX,
            init_start: 1,
            pidns: "pid:[1]".into(),
            pgid: None,
        };
        files::write_json(&dir.run_path(), &run).unwrap();
        let fixture = Self { home, dir, who };
        fixture.output(json!({"id": 2, "result": {"thread": {"id": "saved-thread"}}}));
        fixture
    }

    fn open(&self) -> Engine {
        let opts = Options {
            home: self.home.clone(),
            config_path: self.home.root().join("mork.toml"),
            bin: self.home.root().join("mork"),
            commit: "test".into(),
            release_tag: None,
            dirty: false,
            began: clock::instant(),
            reloaded: None,
            open_web: false,
        };
        let config = crate::config::parse("[mork]\n[git]\nauthor = 'Test <test@example.invalid>'").unwrap();
        let ctx = Context::new(self.home.clone(), config, opts.bin.clone(), Default::default());
        let shared = Shared::new(opts.commit.clone(), false, self.home.root().display().to_string());
        let store = Store::open(&self.home.state_db(), &opts.commit).unwrap();
        let state = store.load().unwrap();
        // Recovery needs the store and job files. The app's listeners and event loop never start.
        Engine {
            scores: Default::default(),
            loaded_config: String::new(),
            reserved_ports: Default::default(),
            bound_web_port: None,
            web_assets: None,
            opts,
            ctx,
            store,
            state,
            shared,
            phase: Phase::Ready,
            live: Default::default(),
            watchers: vec![],
            tx: mpsc::channel().0,
            last_upkeep: None,
            keep: Kept { lock: File::create(self.home.app_lock()).unwrap(), mork: -1, agent: -1 },
            seen: Default::default(),
            routing: Default::default(),
            limits_read: Default::default(),
            pipe: Default::default(),
            views_cache: Default::default(),
            door: Default::default(),
            hooks: Default::default(),
            wakes: Default::default(),
            closing_dirs: Default::default(),
            previews: Default::default(),
            mocks: Default::default(),
            suites: Default::default(),
            tunnels: Default::default(),
            codex_resets: Default::default(),
            update_check: Default::default(),
        }
    }

    fn output(&self, notification: Value) {
        let mut out = OpenOptions::new().create(true).append(true).open(self.dir.out()).unwrap();
        writeln!(out, "{notification}").unwrap();
    }

    fn item(&self, item: Value) {
        self.output(json!({"method": "item/completed", "params": {"item": item, "threadId": "saved-thread"}}));
    }

    fn echo(&self, seq: u64) {
        let input = files::read_json::<Delivery>(&self.dir.input().join(format!("{seq}.json"))).unwrap().unwrap();
        self.item(json!({"type": "userMessage", "id": format!("input-{seq}"), "clientId": input.uuid}));
    }

    fn deliver(&self, engine: &mut Engine, text: &str) -> u64 {
        let mut posted = Poster::for_ctx(&engine.state, engine.decision_ctx(2));
        let seq = posted.post("main", Sender::Operator, Some("echo"), MessageKind::Request, "", text);
        assert!(posted.deliver(&self.who, &Sender::Operator, seq));
        let mut decision = Decision::default();
        posted.finish(&mut decision);
        engine.commit_decided(decision, 2);
        seq
    }

    fn replay(&self) -> Engine {
        let mut engine = self.open();
        engine.recover_jobs();
        assert!(engine.pipe.recovered.is_empty(), "a claimed job queued another launch");
        assert_eq!(engine.state.jobs.len(), 1);
        engine
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(self.home.root());
    }
}

#[test]
fn bundle_exports_survive_until_the_job_folder_is_published() {
    let fixture = Fixture::new();
    let mut engine = fixture.open();
    let jobs = fixture.home.jobs();
    let exports = fixture.home.bundle_exports();
    fs::create_dir(&exports).unwrap();
    let source = exports.join("candidate.bundle");
    fs::write(&source, b"exported bundle").unwrap();
    fs::remove_dir_all(fixture.home.job(JOB)).unwrap();
    let tmp = jobs.join(format!(".tmp-{JOB}"));
    fs::create_dir(&tmp).unwrap();
    fs::hard_link(&source, tmp.join("candidate.bundle")).unwrap();
    let job = engine.state.jobs.get_mut(JOB).unwrap();
    job.io_copies.insert("candidate.bundle".into(), source.display().to_string());

    engine.sweep_bundles();
    assert!(!tmp.exists());
    let job = &engine.state.jobs[JOB];
    let new = NewFolder { spec: &job.spec, stdin: PROMPT.as_bytes(), io_files: &[] };
    let dir = folder::write_with_bundles(&jobs, &new, &job.io_copies).unwrap();
    let bundle = dir.io().join("candidate.bundle");
    assert_eq!(fs::metadata(&bundle).unwrap().ino(), fs::metadata(&source).unwrap().ino());

    engine.sweep_bundles();
    assert!(!source.exists());
    assert_eq!(fs::read(bundle).unwrap(), b"exported bundle");
}

#[test]
fn missing_bundle_export_settles_recorded_clone_on_recovery() {
    let fixture = Fixture::new();
    let mut engine = fixture.open();
    let card = Card::new("test-1".into(), "test", "Clone", Mode::Full, 1, 1);
    let purpose = Purpose::Clone { card: card.id.clone(), at: "a".repeat(40).into(), branch: "main".into() };
    let mut spec = engine.state.jobs[JOB].spec.clone();
    spec.id = "20261014-163012-test-1-clone-0002".into();
    spec.kind = JobKind::Bundle;
    spec.owner = "test-1/clone".into();
    spec.live = None;
    let mut job = pump::job_of(spec, String::new(), Default::default());
    job.purpose = Some(purpose.clone());
    let source = fixture.home.bundle_exports().join("missing.bundle");
    let error = fs::symlink_metadata(&source).unwrap_err();
    job.io_copies.insert("in.bundle".into(), source.display().to_string());
    let job_id = job.id.clone();
    let card_id = card.id.clone();
    let changes = [Change::PutCard(Box::new(card)), Change::PutJob(Box::new(job))];
    engine.store.commit(&changes, &[], 2).unwrap();
    drop(engine);

    let mut engine = fixture.open();
    engine.recover_jobs();
    assert_eq!(engine.pipe.recovered, [(job_id.clone(), true)]);
    engine.launch_recovered();
    assert!(!engine.live.contains_key(&job_id));
    drop(engine);

    let mut engine = fixture.open();
    engine.recover_jobs();
    assert!(engine.pipe.recovered.is_empty());
    let job = &engine.state.jobs[&job_id];
    let words = format!("the folder couldn't be written: {error}");
    assert_eq!(job.status, JobStatus::Settled);
    assert_eq!(job.settled, Some(Settlement::Failed { words: words.clone() }));
    assert_eq!(engine.state.cards[&card_id].failed_job.as_ref(), Some(&purpose));
    let asks: Vec<_> = engine.state.asks.values().filter(|a| a.open && a.card.as_ref() == Some(&card_id)).collect();
    let [ask] = asks.as_slice() else { panic!("expected one open ask for {card_id}, got {asks:?}") };
    assert_eq!((ask.kind, ask.color), (AskKind::Error, Color::Red));
    assert!(ask.text.contains(&words));
}

#[test]
fn running_turn_reattaches_with_its_saved_progress() {
    let fixture = Fixture::new();
    let lock = File::create(fixture.dir.lock()).unwrap();
    assert!(mork_sys::try_lock_exclusive(&lock).unwrap());
    fixture.item(json!({"type": "commandExecution", "id": "step-1", "command": "pwd"}));

    for _ in 0..2 {
        let mut engine = fixture.replay();
        engine.watch_jobs();
        let job = &engine.state.jobs[JOB];
        assert_eq!(job.status, JobStatus::Running);
        assert_eq!(job.settled, None);
        assert_eq!(engine.state.agents[AGENT].status, AgentStatus::Working { job: JOB.into() });
        assert_eq!(engine.seen[AGENT].steps, ["pwd"]);
        assert_eq!(engine.store.events_since("job.running", 0).unwrap().len(), 1);
    }
}

#[test]
fn retry_notice_ids_match_between_live_and_retained_turns() {
    let fixture = Fixture::new();
    let lock = File::create(fixture.dir.lock()).unwrap();
    assert!(mork_sys::try_lock_exclusive(&lock).unwrap());
    let unstamped = json!({"method": "error", "params": {
        "threadId": "saved-thread", "willRetry": true, "error": {"message": "Reconnecting... waiting for network"}
    }});
    fixture.output(unstamped.clone());
    // The early notice must fall outside the retained reader's 4 MiB tail.
    let mut out = OpenOptions::new().append(true).open(fixture.dir.out()).unwrap();
    out.set_len(5 * 1024 * 1024).unwrap();
    writeln!(out).unwrap();
    let mut stamped = unstamped.clone();
    stamped["emittedAtMs"] = json!(1_000);
    for notice in [unstamped.clone(), unstamped, stamped.clone(), stamped] {
        fixture.output(notice);
    }

    let mut engine = fixture.replay();
    engine.watch_jobs();
    let live = engine.seen[AGENT].turn.as_ref().unwrap();
    let retained = engine.retained_turn(&JOB.into()).unwrap();
    let ids: std::collections::BTreeSet<_> = live.after.iter().map(|detail| &detail.id).collect();
    assert_eq!(live.after.len(), 5);
    assert_eq!(ids.len(), 5);
    assert!(retained.cut);
    assert_eq!(retained.after, live.after[1..]);
}

#[test]
fn live_codex_reasoning_and_tools_acknowledge_steers() {
    let pending = |engine: &Engine, seq| {
        conversation::messages(&engine.state, "main", None, None)
            .messages
            .into_iter()
            .find(|message| message.seq == seq)
            .unwrap()
            .pending
    };
    for kind in ["reasoning", "commandExecution", "sleep", "imageView", "imageGeneration"] {
        let fixture = Fixture::new();
        let lock = File::create(fixture.dir.lock()).unwrap();
        assert!(mork_sys::try_lock_exclusive(&lock).unwrap());
        let mut engine = fixture.replay();
        let read = fixture.deliver(&mut engine, "First message");
        fixture.echo(read);
        fixture.output(json!({"method": "item/started", "params": {
            "threadId": "child-thread", "item": {"type": kind, "id": "child-output"}
        }}));
        engine.watch_jobs();
        assert_eq!(pending(&engine, read), Some(true), "{kind}");

        fixture.output(json!({"method": "item/started", "params": {
            "threadId": "saved-thread", "item": {"type": kind, "id": "output"}
        }}));
        let refused = engine
            .decided(Command::MessageSendNow { place: "main".into(), seq: read }, Sender::Operator, None)
            .unwrap_err();
        assert_eq!(refused.message, "the recipient has already read this message", "{kind}");
        assert_eq!(pending(&engine, read), None, "{kind}");
        assert_eq!(engine.state.world.live_reads[JOB], [read], "{kind}");

        let late = fixture.deliver(&mut engine, "Second message");
        fixture.echo(late);
        fixture.item(json!({"type": kind, "id": "output"}));
        engine.watch_jobs();
        assert_eq!(pending(&engine, late), Some(true), "{kind}");
        assert_eq!(engine.state.world.live_reads[JOB], [read], "{kind}");
    }
}

#[test]
fn recovered_claude_credit_rejection_is_persisted_before_retry() {
    use mork_core::state::CreditClosure;
    use mork_types::usage::ClaudeAccountStatus;

    const MODEL: &str = "claude-fable-5-2";
    const RESET: i64 = 4_102_444_800;
    let fixture = Fixture::new();
    let mut engine = fixture.open();
    let mut job = engine.state.jobs[JOB].clone();
    job.spec.argv = ["claude", "--model", MODEL, "--effort", "high"].map(str::to_owned).into();
    job.account = Some("team".into());
    job.auth_stamp = Some("stamp".into());
    let other = CreditClosure { stamp: Some("other-stamp".into()), reset_ms: None };
    let changes = [
        Change::PutJob(Box::new(job)),
        Change::PutCreditClosure { account: "max".into(), model: MODEL.into(), closure: other.clone() },
        Change::PutCreditClosure { account: "team".into(), model: "claude-opus-5-5".into(), closure: other.clone() },
    ];
    engine.store.commit(&changes, &[], 2).unwrap();
    drop(engine);
    fixture.output(json!({"type": "rate_limit_event", "rate_limit_info": {
        "status": "rejected", "errorCode": "credits_required", "resetsAt": RESET
    }}));
    fixture
        .output(json!({"type": "result", "is_error": true, "api_error_code": "credits_required", "result": "credits"}));
    files::write_json(
        &fixture.dir.exit_path(),
        &ExitRecord { code: Some(1), signal: None, ended_ms: 3, stopped: false, left: vec![], error: None },
    )
    .unwrap();

    let mut engine = fixture.open();
    engine.views_cache.claude_accounts.statuses.insert("team".into(), ClaudeAccountStatus::ready_with("stamp"));
    engine.recover_jobs();
    assert!(matches!(engine.state.agents[AGENT].owed, Some(Owed::Retry { .. })));
    assert!(matches!(engine.state.jobs[JOB].settled, Some(Settlement::Failed { .. })));
    assert!(engine.state.limits.is_empty());
    drop(engine);

    let reopened = fixture.open();
    let closures = &reopened.state.credit_closures;
    assert_eq!(closures["team"][MODEL], CreditClosure { stamp: Some("stamp".into()), reset_ms: Some(RESET * 1000) });
    assert_eq!(closures["team"]["claude-opus-5-5"], other);
    assert_eq!(closures["max"][MODEL], other);
}

#[test]
fn completed_turn_applies_its_reply_and_input_receipts_once() {
    let fixture = Fixture::new();
    let mut before = fixture.open();
    let read = fixture.deliver(&mut before, "First message");
    let missed = fixture.deliver(&mut before, "Second message");
    drop(before);
    let input = |seq| files::read_json::<Delivery>(&fixture.dir.input().join(format!("{seq}.json"))).unwrap().unwrap();
    fixture.echo(read);
    fixture.item(
        json!({"type": "agentMessage", "id": "reply", "text": json!({"message": "Recovered reply"}).to_string()}),
    );
    fixture.echo(missed);
    fixture.output(json!({"method": "turn/completed", "params": {"turn": {"status": "completed"}}}));
    files::write_json(
        &fixture.dir.exit_path(),
        &ExitRecord { code: Some(0), signal: None, ended_ms: 3, stopped: false, left: vec![], error: None },
    )
    .unwrap();
    assert!(input(missed).text.contains("Second message"));

    for _ in 0..2 {
        let engine = fixture.replay();
        let job = &engine.state.jobs[JOB];
        assert_eq!(job.settled, Some(Settlement::Applied));
        assert_eq!(job.read.as_deref(), Some([read].as_slice()));
        let agent = &engine.state.agents[AGENT];
        assert_eq!(agent.missed, [missed]);
        assert_eq!(agent.owed, Some(Owed::Wake));
        assert_eq!(
            engine
                .state
                .messages_in("main")
                .filter(|m| m.from == Sender::Agent(AGENT.into()) && m.text == "Recovered reply")
                .count(),
            1
        );
        assert_eq!(engine.store.events_since("job.settled", 0).unwrap().len(), 1);
    }
}

#[test]
fn cut_turn_keeps_one_retry_for_the_original_request() {
    let fixture = Fixture::new();
    // Even a complete JSON value is an unfinished line until the supervisor writes its newline.
    let mut out = OpenOptions::new().append(true).open(fixture.dir.out()).unwrap();
    write!(out, "{}", json!({"method": "turn/completed", "params": {"turn": {"status": "completed"}}})).unwrap();
    drop(out);

    for _ in 0..2 {
        let engine = fixture.replay();
        assert_eq!(engine.state.jobs[JOB].settled, Some(Settlement::Cut));
        let agent = &engine.state.agents[AGENT];
        assert_eq!(agent.cuts, 1);
        assert!(
            matches!(&agent.owed, Some(Owed::Retry { request: Some(id), prompt, resume: true, .. }) if id == JOB && prompt.ends_with(PROMPT))
        );
        assert_eq!(engine.store.events_since("job.settled", 0).unwrap().len(), 1);
    }
}

#[test]
fn fresh_on_idle_seat_clears_live_seen_context() {
    let fixture = Fixture::new();
    let mut engine = fixture.open();
    let key = mork_types::AgentKey::new(AGENT);
    let mut agent = engine.state.agents[AGENT].clone();
    agent.status = AgentStatus::Idle;
    agent.session_started = true;
    agent.context = Some(42_000);
    let mut job = engine.state.jobs[JOB].clone();
    job.settled = Some(Settlement::Applied);
    engine.state.commit(&[Change::PutAgent(agent), Change::PutJob(Box::new(job))]);
    engine.seen.insert(
        key.clone(),
        crate::runtime::AgentSeen {
            context: Some(crate::cli::ContextReport { used: 42_000, window: Some(200_000), model: None }),
            ..Default::default()
        },
    );

    engine.decided(Command::Fresh { agent: AGENT.into() }, Sender::Operator, None).unwrap();
    assert!(engine.seen[AGENT].context.is_none(), "idle /fresh must clear live seen context");
    assert!(engine.outside(None).agents[AGENT].context.is_none());
    let contexts = engine.usage()["usage"]["contexts"].as_array().unwrap().clone();
    assert!(contexts.iter().all(|c| c["agent"] != AGENT), "{contexts:?}");
}

#[test]
fn recovered_unclaimed_vibe_jobs_settle_cut_without_launching() {
    for write_folder in [false, true] {
        let f = Fixture::new();
        let mut engine = f.open();
        let job_id = mork_types::JobId::new(JOB);
        let mut job = engine.state.jobs[&job_id].clone();
        job.spec.argv = crate::cli::vibe::argv();
        job.spec.live = Some(Live::Vibe {
            session: None,
            new_session: Some("77777777-7777-4777-8777-777777777777".into()),
            cwd: f.home.root().display().to_string(),
            images: vec![],
            model: mork_types::config::MISTRAL_5_FLASH.into(),
            effort: mork_types::config::Effort::Max,
            web: false,
            style: None,
        });
        job.spec.env.insert("HOME".into(), f.home.seat_home(JOB).display().to_string());
        engine.state.jobs.insert(job_id.clone(), job);
        // Remove claim/run (and folder when testing WriteAndLaunch) to simulate unclaimed recovery.
        let _ = fs::remove_file(f.dir.claim_path());
        let _ = fs::remove_file(f.dir.run_path());
        if !write_folder {
            fs::remove_dir_all(f.home.job(JOB)).unwrap();
        }
        engine.recover_jobs();
        assert_eq!(engine.pipe.recovered, vec![(job_id.clone(), !write_folder)]);
        engine.launch_recovered();
        assert_eq!(engine.state.jobs[&job_id].settled, Some(Settlement::Cut));
        assert!(!engine.live.contains_key(&job_id));
        if !write_folder {
            assert!(!f.dir.exists(), "WriteAndLaunch must not write folder when Vibe is unverified");
        }
        assert!(!f.dir.claim_path().exists());
    }
}

#[test]
fn missing_entity_not_found_retried_defaults_false_and_upgrades_from_v77() {
    let fixture = Fixture::new();
    let store = Store::open(&fixture.home.state_db(), "test").unwrap();
    assert_eq!(store.version, crate::store::schema::NEWEST);
    assert_eq!(crate::store::schema::DRAINED, 76);
    let mut job_val = serde_json::to_value(&store.load().unwrap().jobs[JOB]).unwrap();
    job_val.as_object_mut().unwrap().remove("entity_not_found_retried");
    let mut agent_val = serde_json::to_value(&store.load().unwrap().agents[AGENT]).unwrap();
    agent_val["owed"] = json!({"why": "retry", "prompt": PROMPT, "resume": true, "corrects": null});
    drop(store);

    let conn = rusqlite::Connection::open(fixture.home.state_db()).unwrap();
    conn.execute("UPDATE jobs SET data = ?1 WHERE id = ?2", rusqlite::params![job_val.to_string(), JOB]).unwrap();
    conn.execute(
        "UPDATE entities SET data = ?1 WHERE kind = 'agent' AND id = ?2",
        rusqlite::params![agent_val.to_string(), AGENT],
    )
    .unwrap();
    conn.pragma_update(None, "user_version", 77).unwrap();
    drop(conn);

    let reopened = Store::open(&fixture.home.state_db(), "test").unwrap();
    assert_eq!(reopened.version, crate::store::schema::NEWEST);
    let state = reopened.load().unwrap();
    assert!(!state.jobs[JOB].entity_not_found_retried);
    assert!(matches!(state.agents[AGENT].owed, Some(Owed::Retry { entity_not_found_retried: false, .. })));
}

#[test]
fn agy_entity_not_found_recovers_one_retry_then_surfaces_error_when_spent() {
    const EXACT_404: &str = "NOT_FOUND (code 404): Requested entity was not found.";
    let seed = |spent: bool| {
        let fixture = Fixture::new();
        let mut engine = fixture.open();
        let card = Card::new("fac-99".into(), "test", "Retry", Mode::Full, 1, 1);
        let who = Who { key: AGENT.into(), seat: "echo".into(), role: Role::Echo, place: "fac-99".into() };
        let mut job = engine.state.jobs[JOB].clone();
        job.spec.argv = ["agy", "--model", "gemini-4-neon-high"].map(str::to_owned).into();
        job.spec.live = None;
        job.entity_not_found_retried = spent;
        let mut agent = new_agent(&who);
        agent.status = AgentStatus::Working { job: job.id.clone() };
        engine
            .store
            .commit(&[Change::PutCard(Box::new(card)), Change::PutAgent(agent), Change::PutJob(Box::new(job))], &[], 2)
            .unwrap();
        drop(engine);
        fs::write(fixture.dir.out(), "").unwrap();
        fixture.output(json!({"event": "init", "conversation_id": "conv-1"}));
        fixture.output(
            json!({"event": "result", "result": {"status": "ERROR", "error": EXACT_404, "finished_reason": "error"}}),
        );
        files::write_json(
            &fixture.dir.exit_path(),
            &ExitRecord { code: Some(0), signal: None, ended_ms: 3, stopped: false, left: vec![], error: None },
        )
        .unwrap();
        fixture
    };

    // Unspent retry recovers to Owed::Retry with the check-completed-steps note and no error ask.
    let first = seed(false);
    let engine = first.replay();
    assert_eq!(engine.state.jobs[JOB].settled, Some(Settlement::Failed { words: EXACT_404.into() }));
    assert!(engine.state.asks.is_empty());
    let agent = &engine.state.agents[AGENT];
    assert_eq!(agent.status, AgentStatus::Idle);
    assert!(matches!(
        &agent.owed,
        Some(Owed::Retry { resume: true, retries: Some(id), entity_not_found_retried: true, prompt, .. })
            if id == JOB && prompt.contains("Check completed steps before continuing") && prompt.ends_with(PROMPT)
    ));

    // An already-spent retry failing again surfaces AgentStatus::Error and an AskKind::Error with no loop.
    let second = seed(true);
    let engine = second.replay();
    assert_eq!(engine.state.jobs[JOB].settled, Some(Settlement::Failed { words: EXACT_404.into() }));
    assert!(matches!(engine.state.agents[AGENT].status, AgentStatus::Error { .. }));
    assert!(engine.state.agents[AGENT].owed.is_none());
    let asks: Vec<_> = engine.state.asks.values().filter(|a| a.open && a.kind == AskKind::Error).collect();
    assert_eq!(asks.len(), 1);
}

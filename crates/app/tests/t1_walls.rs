// The wall (1.4.11): T1.33-T1.39, T1.53.
// why: test code: a failed unwrap is the test failing, which 1.12.4 leaves to tests.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, dead_code)]

mod common;

use std::time::Duration;

use common::{Rig, wait_until};
use serde_json::{Value, json};

const LONG: Duration = Duration::from_secs(40);

// Where every wall of the rig's project shows a card's own clone, whichever card (fac-875).
fn in_wall(rel: &str) -> String {
    std::path::Path::new("/work/mork").join(rel).display().to_string().trim_end_matches('/').to_owned()
}

fn agy_echo(rig: &Rig) {
    let who = mork_core::messages::places::Who {
        key: "main/echo".into(),
        seat: "echo".into(),
        role: mork_types::reply::Role::Echo,
        place: "main".into(),
    };
    let mut echo = mork_core::post::new_agent(&who);
    echo.choice = Some(mork_types::state::Choice {
        cli: mork_types::config::Cli::Agy,
        account: None,
        model: "gemini-4-neon".into(),
        effort: mork_types::config::Effort::High,
        by: "operator".into(),
    });
    rig.put(vec![mork_core::state::Change::PutAgent(echo)]);
}

// The tests' echo on a Claude pool, as the operator's pick puts it there.
fn claude_echo(rig: &Rig, pool: &str) {
    let who = mork_core::messages::places::Who {
        key: "main/echo".into(),
        seat: "echo".into(),
        role: mork_types::reply::Role::Echo,
        place: "main".into(),
    };
    let mut echo = mork_core::post::new_agent(&who);
    if let Some(choice) = echo.choice.as_mut() {
        choice.account = Some(pool.into());
    }
    rig.put(vec![mork_core::state::Change::PutAgent(echo)]);
}

fn probe(rig: &mut Rig, spec: Value) -> Value {
    probe_on(rig, "claude", spec)
}

fn probe_on(rig: &mut Rig, fake: &str, spec: Value) -> Value {
    rig.scenario(json!([{"fake": fake, "steps": [
        {"do": "init"}, {"do": "probe", "spec": spec}, {"do": "echo", "text": "probed"}]}]));
    if rig.app.is_none() {
        rig.start();
    }
    let before = rig.jobs("main/echo").len();
    rig.echo("probe");
    wait_until("the probe's job", LONG, || rig.jobs("main/echo").len() > before);
    rig.wait_settled(LONG);
    probe_line(rig).unwrap_or_else(|| panic!("no probe line; app log: {}", rig.app_log()))
}

fn job_dir(rig: &Rig) -> std::path::PathBuf {
    let j = rig.jobs("main/echo").pop().unwrap();
    rig.fhome().join("jobs").join(j.id.as_str())
}

// The echo seat's `io/` folder, its `$MORK_IO` in every turn (fac-654).
fn seat_io(rig: &Rig) -> std::path::PathBuf {
    let j = rig.jobs("main/echo").pop().unwrap();
    j.spec.env.get("MORK_IO").map(std::path::PathBuf::from).unwrap()
}

fn probe_line(rig: &Rig) -> Option<Value> {
    let out = std::fs::read_to_string(job_dir(rig).join("out.jsonl")).ok()?;
    out.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()).find(|v| v["type"] == "probe")
}

#[cfg(feature = "faults")]
mod walled {
    use super::*;

    // 1.10.9, 1.10.10: with `MORK_UNWALLED=1` a wall test skips, saying why; without it, it never
    // does. In the train's walled phase its skip is recorded for the unwalled phase (fac-65).
    #[test]
    fn r1_10_10_wall_tests_skip_only_when_unwalled() {
        let run_one = |test: &str, unwalled: bool, train: &[(&str, &str)]| {
            let mut c = std::process::Command::new(std::env::current_exe().unwrap());
            c.args([test, "--exact", "--nocapture", "--test-threads=1"]);
            c.env_remove(common::TRAIN_PHASE).env_remove(common::WALL_TESTS).envs(train.iter().copied());
            if unwalled {
                c.env("MORK_UNWALLED", "1")
            } else {
                c.env_remove("MORK_UNWALLED")
            };
            let out = c.output().unwrap();
            (
                out.status.success(),
                format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)),
            )
        };
        let run = |unwalled: bool, train: &[(&str, &str)]| run_one("walled::t1_33_what_a_wall_sees", unwalled, train);
        let (ok, text) = run(true, &[]);
        assert!(ok && text.contains("skipped: T1.33") && text.contains("MORK_UNWALLED=1"), "{text}");
        let record = std::env::temp_dir().join(format!("wall-tests-record-{}", std::process::id()));
        let file = record.display().to_string();
        let (ok, text) = run(true, &[(common::TRAIN_PHASE, "walled"), (common::WALL_TESTS, &file)]);
        let recorded = std::fs::read_to_string(&record).unwrap_or_default();
        let _ = std::fs::remove_file(&record);
        assert!(ok && recorded == "walled::t1_33_what_a_wall_sees\n", "{recorded:?}: {text}");
        // Only the walled phase, given its record, records: unwalled, a leaked record stays unwritten.
        // Each skip still passes; failing one in the train is fac-123's, after fac-65's reload.
        for train in [
            &[(common::TRAIN_PHASE, "unwalled")][..],
            &[(common::TRAIN_PHASE, "unwalled"), (common::WALL_TESTS, &file)],
            &[(common::TRAIN_PHASE, "walled")],
        ] {
            let (ok, text) = run(true, train);
            assert!(ok && text.contains("skipped: T1.33"), "{train:?}: {text}");
            assert!(!record.exists(), "{train:?}: a skip was recorded: {text}");
        }
        // T1.34's own skip, below ABI 6, starts no wall: it says why, and the walled phase records it.
        let t1_34 = "walled::t1_34_sockets_and_ports";
        let (ok, text) = run_one(t1_34, false, &[("MORK_TEST_LANDLOCK_ABI", "5")]);
        assert!(ok && text.contains("skipped: T1.34: Landlock ABI 5 is below 6"), "{text}");
        let below = [("MORK_TEST_LANDLOCK_ABI", "5"), (common::TRAIN_PHASE, "walled"), (common::WALL_TESTS, &file)];
        let (ok, text) = run_one(t1_34, false, &below);
        let recorded = std::fs::read_to_string(&record).unwrap_or_default();
        let _ = std::fs::remove_file(&record);
        assert!(ok && recorded == format!("{t1_34}\n"), "{recorded:?}: {text}");
        if common::wall_test("the walled half of 1.10.10's check") {
            return;
        }
        let (ok, text) = run(false, &[]);
        assert!(ok && !text.contains("skipped:") && text.contains("1 passed"), "{text}");
    }

    #[test]
    fn configured_ticket_token_is_masked_in_the_wall() {
        if common::wall_test("configured tickets token") {
            return;
        }
        let mut rig = Rig::new();
        let token = rig.t.bin().join("ticket-token");
        let github = rig.t.bin().join("github-token");
        // An invalid credential keeps this wall test entirely offline.
        std::fs::write(&github, "fixture secret").unwrap();
        std::fs::write(&token, "sample-ticket-secret").unwrap();
        let cfg = rig.config(&format!(
            r#"[projects.mork.tickets]
kind = "azure-devops"
api = "https://example.invalid/api"
page = "https://example.invalid/tickets/"
token = "{}"
[projects.mork.forge]
kind = "github"
owner = "fixture"
repo = "fixture"
token = "{}"
"#,
            token.display(),
            github.display()
        ));
        rig.write_config(&cfg);
        let result = probe(&mut rig, json!({"read": [&token,&github]}));
        assert_eq!(result["read"][token.display().to_string()], "READ ", "{result}");
        assert_eq!(result["read"][github.display().to_string()], "READ ", "{result}");
    }

    const HIDDEN_NAMES: &[&str] = &[
        "ACCESS.md",
        "access-shape.txt",
        ".env",
        ".session-secret",
        "client-key.pem",
        "setup-credentials.ps1",
        "update-sudo-passwords.py",
    ];
    const PUBLIC_NAMES: &[&str] = &["visible", "access.md", "client-key.pem.bak", "secrets.ts", "NewPasswordCtrl.js"];

    fn listed_folder(rig: &mut Rig) -> std::path::PathBuf {
        let work = rig.t.home().join("Work");
        let data = work.join("data");
        std::fs::create_dir_all(data.join("ACCESS-private")).unwrap();
        for name in HIDDEN_NAMES {
            std::fs::write(data.join(name), "a dummy secret").unwrap();
        }
        for name in PUBLIC_NAMES {
            std::fs::write(data.join(name), "whole").unwrap();
        }
        std::fs::write(data.join("ACCESS-private/hidden"), "a dummy secret").unwrap();
        let cfg = rig.config(&format!("data = \"{}\"", data.display())).replacen(
            "toolchains = [",
            &format!(r#"toolchains = [{{ path = "{}", hide = ["ACCESS*", "access-shape.txt", ".env", ".session-secret", "*-key.pem", "setup-credentials.*", "*sudo-password*"] }}, "#, work.display()),
            1,
        );
        rig.write_config(&cfg);
        work
    }

    fn plant_wall(rig: &Rig) -> [std::path::PathBuf; 3] {
        let secrets =
            [rig.t.home().join("dummy-secret"), rig.t.tmp().join("dummy-secret"), rig.t.xdg().join("dummy-secret")];
        for secret in &secrets {
            std::fs::write(secret, "a dummy secret").unwrap();
        }
        let f = rig.fhome();
        let other = ["jobs/20200101-000000-other-0000/io", "io/20200101-000000-other-0000"];
        for dir in ["mirrors/proj", "clones/other-card", "logins/claude/max"].iter().chain(&other) {
            std::fs::create_dir_all(f.join(dir)).unwrap();
        }
        std::fs::write(f.join("clones/other-card/visible"), "whole").unwrap();
        std::fs::write(f.join("logins/claude/max/.credentials.json"), "a dummy login").unwrap();
        std::fs::write(rig.t.root.join("public"), "whole").unwrap();
        secrets
    }

    fn assert_listed(r: &Value, root: &std::path::Path) {
        for name in HIDDEN_NAMES {
            assert_eq!(r["read"][root.join(name).display().to_string()], "READ ", "{name}: {r}");
        }
        for name in PUBLIC_NAMES {
            assert_eq!(r["read"][root.join(name).display().to_string()], "READ whole", "{name}: {r}");
        }
        assert_eq!(r["exists"][root.join("ACCESS-private/hidden").display().to_string()], false, "{r}");
    }

    fn assert_hidden(r: &Value, secrets: &[std::path::PathBuf], hidden: &[std::path::PathBuf]) {
        for secret in secrets {
            assert!(!r["read"][secret.display().to_string()].as_str().unwrap().starts_with("READ"), "{r}");
        }
        for path in hidden {
            assert_eq!(r["exists"][path.display().to_string()], false, "{}: {r}", path.display());
        }
    }

    struct CrashFixture(std::path::PathBuf);

    impl Drop for CrashFixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    fn crash_fixture(rig: &Rig) -> Option<CrashFixture> {
        let name = rig.t.root.file_name()?.to_str()?;
        // No `.crash` suffix: the desktop's crash notifier would report it to the operator.
        let path = std::path::Path::new("/var/crash").join(format!("mork-test-{name}"));
        let mut file = std::fs::OpenOptions::new().write(true).create_new(true).open(&path).ok()?;
        let fixture = CrashFixture(path);
        std::io::Write::write_all(&mut file, b"a dummy crash secret").ok()?;
        Some(fixture)
    }

    #[test]
    fn t1_33_what_a_wall_sees() {
        if common::wall_test("T1.33") {
            return;
        }
        let mut rig = Rig::new();
        let work = listed_folder(&mut rig);
        let mut secrets = plant_wall(&rig).to_vec();
        let crash = crash_fixture(&rig);
        if let Some(crash) = &crash {
            secrets.push(crash.0.clone());
        }
        let f = rig.fhome();
        let bus = rig.t.xdg().join("bus");
        let _bus = std::os::unix::net::UnixListener::bind(&bus).unwrap();
        let hidden = [
            f.join("state.db"),
            f.join("jobs/20200101-000000-other-0000"),
            f.join("io/20200101-000000-other-0000"),
            f.join("mirrors"),
            f.join("mork.sock"),
            "/run/dbus/system_bus_socket".into(),
            bus.clone(),
            f.join("login-home"),
            f.join("agent-home"),
            // The tests' echo runs Claude on no pool, so no login is in its wall.
            f.join("logins"),
        ];
        let mut read = secrets.to_vec();
        read.extend(HIDDEN_NAMES.iter().chain(PUBLIC_NAMES).map(|n| work.join("data").join(n)));
        let public = [rig.t.root.join("public"), f.join("clones/other-card/visible")];
        read.extend(public.clone());
        let mut exists = hidden.to_vec();
        exists.push(work.join("data/ACCESS-private/hidden"));
        let mut readonly = vec![rig.t.root.clone(), work.clone(), f.join("clones/other-card")];
        if crash.is_some() {
            readonly.push("/var/crash".into());
        }
        let mut writable = readonly.to_vec();
        writable.push("$HOME".into());
        let r = probe(
            &mut rig,
            json!({
                "read": read, "exists": exists,
                "unix": [f.join("run/agent.sock"), bus.clone()], "writable": writable,
            }),
        );
        assert_hidden(&r, &secrets, &hidden);
        for path in &public {
            assert_eq!(r["read"][path.display().to_string()], "READ whole", "{r}");
        }
        for path in &readonly {
            assert_eq!(r["writable"][path.display().to_string()], "EROFS", "{r}");
        }
        assert_listed(&r, &work.join("data"));
        let sock = r["unix"][f.join("run/agent.sock").display().to_string()].as_str().unwrap();
        assert!(sock.starts_with("CONNECTED") && sock.contains("hello"), "{r}");
        assert!(!r["unix"][bus.display().to_string()].as_str().unwrap().starts_with("CONNECTED"), "{r}");
        assert_eq!(r["writable"]["$HOME"], "WROTE");
        let r = probe(&mut rig, json!({"writable": ["$IO"]}));
        assert_eq!(r["writable"]["$IO"], "WROTE", "{r}");
        assert!(seat_io(&rig).starts_with(f.join("io")), "its $MORK_IO is its seat's folder");
    }

    #[test]
    fn seat_homes_isolate_foreman_and_reviewer() {
        if common::wall_test("seat homes") {
            return;
        }
        use mork_types::card::{Mode, Stage};
        let mut rig = Rig::new();
        let cfg = rig.config("").replace("[mork]\n", "[mork]\ncaches = ['shared']\ncache_files = ['cache.lock']\n");
        rig.write_config(&cfg);
        let mut card = rig.card("ex-1", Mode::Review);
        card.stage = Stage::Review;
        rig.put_cards(vec![card]);
        let work = rig.fhome().join("work/ex-1");
        let lock = r#"stat -c '%d:%i' "$HOME/cache.lock" > "$MORK_IO/lock-id""#;
        let first = r#"echo private > "$HOME/marker" && echo "$HOME" > "$HOME/shared/foreman""#;
        let hidden = r#"test ! -e "$(cat "$HOME/shared/foreman")/marker""#;
        let spec = json!({"read":["$HOME/shared/foreman"],"exec":[["sh","-c",hidden]],
            "exists":[work,rig.fhome().join("agent-home"),rig.fhome().join("login-home"),
                      rig.fhome().join("logins/claude"),rig.fhome().join("logins/agy")],
            "writable":["$HOME",rig.fhome().join("logins/codex")]});
        rig.scenario(json!([
            {"agent":"ex-1/foreman","steps":[{"do":"sh","script":first},{"do":"sh","script":lock},
             {"do":"probe","spec":{"writable":[work]}},
             {"do":"ctl","args":["spawn","ex-1","reviewer","--difficulty","correctness=3.5","--topic","Homes","Inspect the home."]},{"do":"hang"}]},
            {"agent":"ex-1/reviewer-1","steps":[{"do":"sh","script":lock},{"do":"probe","spec":spec},{"do":"hang"}]}
        ]));
        rig.start();
        rig.say("ex-1", "Go.");
        let seen = |key| {
            let job = rig.jobs(key).into_iter().next()?;
            let probe = rig.out_lines(&job).into_iter().find(|v| v["type"] == "probe")?;
            Some((job, probe))
        };
        wait_until("reviewer home probe", LONG, || seen("ex-1/reviewer-1").is_some());
        let (foreman, a) = seen("ex-1/foreman").unwrap();
        let (reviewer, b) = seen("ex-1/reviewer-1").unwrap();
        assert_eq!(a["writable"][work.display().to_string()], "WROTE");
        assert!(b["exists"].as_object().unwrap().values().all(|v| v == false), "{b}");
        assert!(b["writable"].as_object().unwrap().values().all(|v| v == "WROTE"), "{b}");
        let first = &foreman.spec.env["HOME"];
        assert_ne!(first, &reviewer.spec.env["HOME"]);
        assert!(std::path::Path::new(first).join("marker").is_file());
        assert_eq!(std::fs::read_to_string(rig.fhome().join("caches/shared/foreman")).unwrap().trim(), first);
        assert!(b["read"]["$HOME/shared/foreman"].as_str().unwrap().starts_with("READ /"), "{b}");
        assert_eq!(b["exec"][0]["code"], 0, "{b}");
        let lock_id = |job: &mork_types::state::Job| {
            std::fs::read_to_string(std::path::Path::new(&job.spec.env["MORK_IO"]).join("lock-id")).unwrap()
        };
        let id = lock_id(&foreman);
        assert!(id.contains(':'));
        assert_eq!(id, lock_id(&reviewer));
        rig.send(json!({"stop":{"card":"ex-1"}}));
        rig.wait_settled(LONG);
    }

    #[test]
    fn checks_wall_hides_cli_logins() {
        if common::wall_test("check job logins") {
            return;
        }
        use mork_types::card::{Mode, Stage};
        let mut rig = Rig::new();
        let head = mork_types::Sha::new(common::builds::mork_repo(&rig, 1).remove(0));
        let repo = rig.t.root.join("mork-repo");
        // An owed check has already had its submitted commit taken into the project's mirror.
        common::builds::git(&rig.fhome(), &["clone", "--bare", repo.to_str().unwrap(), "mirrors/mork"]);
        rig.write_config(
            &rig.config(&format!("checks = {{ command = 'fake-checks', folder = {:?} }}", repo.display().to_string())),
        );
        let mut card = rig.card("ex-1", Mode::Full);
        card.stage = Stage::Checks;
        card.head = Some(head.clone());
        let purpose = mork_types::work::Purpose::Check { card: card.id.clone(), head: head.clone(), fork: head };
        rig.put_cards(vec![card]);
        rig.put(vec![mork_core::state::Change::PutOwedWork(purpose)]);
        let logins = rig.fhome().join("logins");
        std::fs::create_dir_all(&logins).unwrap();
        let clone = rig.fhome().join("clones/ex-1");
        let spec =
            json!({"exists": [logins, rig.fhome().join("login-home"), clone], "writable": ["$HOME", in_wall("")]});
        rig.scenario(json!([{"fake":"fake-checks","steps":[{"do":"probe","spec":spec},{"do":"exit","code":1}]}]));
        rig.start();
        let seen = || {
            let job = rig.jobs("ex-1/check").into_iter().next()?;
            rig.out_lines(&job).into_iter().find(|v| v["type"] == "probe")
        };
        wait_until("the check job's wall probe", LONG, || seen().is_some());
        let report = seen().unwrap();
        assert!(report["exists"].as_object().unwrap().values().all(|v| v == false), "{report}");
        assert_eq!(report["writable"]["$HOME"], "WROTE", "{report}");
        // fac-875: the checks run in the clone where its seats' walls show it, as their caches name it.
        assert_eq!(report["writable"][in_wall("")], "WROTE", "{report}");
        assert_eq!(report["cwd"], in_wall(""), "{report}");
    }

    #[test]
    fn job_home_for_work_depends_on_the_card() {
        if common::wall_test("work job HOME") {
            return;
        }
        use mork_types::card::{Mode, Stage};
        use mork_types::work::Purpose;

        let mut rig = Rig::new();
        let agent_home = rig.agent_home();
        let own_home = rig.fhome().join("own-home");
        std::fs::write(agent_home.join("marker"), "shared home").unwrap();
        let spec = json!({"exists": [agent_home, own_home], "writable": ["$HOME"]});
        let install = format!("probe {}", mork_engine::jobs::door_ssh::quoted(&spec.to_string()));
        let other_repo = rig.t.root.join("other-repo");
        std::fs::create_dir(&other_repo).unwrap();
        let cfg = rig.config(&format!("install = {install:?}"));
        rig.write_config(&format!(
            "{cfg}\n[projects.other]\nrepo = {repo:?}\nboard = {{ kind = 'markdown', path = {repo:?} }}\ninstall = {install:?}\ntest = 'true'\n",
            repo = other_repo.display().to_string(),
        ));

        let own = rig.card("ex-1", Mode::Full);
        let mut outside = rig.card("ex-2", Mode::Review);
        outside.stage = Stage::Review;
        outside.review = Some(Box::default());
        let mut other = rig.card("ex-3", Mode::Full);
        other.project = "other".into();
        let cards = vec![own, outside, other];
        let install_jobs = cards
            .iter()
            .map(|card| mork_core::state::Change::PutOwedWork(Purpose::Install { card: card.id.clone(), cloned: None }))
            .collect();
        rig.put_cards(cards);
        rig.put(install_jobs);
        rig.start();

        for (id, expected, hidden) in
            [("ex-1", &own_home, &agent_home), ("ex-2", &agent_home, &own_home), ("ex-3", &agent_home, &own_home)]
        {
            let owner = format!("{id}/install");
            let seen = || {
                let job = rig.jobs(&owner).into_iter().next()?;
                let report = rig.out_lines(&job).into_iter().find(|line| line["type"] == "probe")?;
                Some((job.spec.env["HOME"].clone(), report))
            };
            wait_until(&format!("{owner}'s wall probe"), LONG, || seen().is_some());
            let (home, report) = seen().unwrap();
            assert_eq!(home, expected.display().to_string(), "{id}");
            assert_eq!(report["writable"]["$HOME"], "WROTE", "{id}: {report}");
            assert_eq!(report["exists"][hidden.display().to_string()], false, "{id}: {report}");
        }
        let identity = std::fs::read_to_string(own_home.join(".gitconfig")).unwrap();
        assert!(identity.contains("test@example.invalid"), "{identity}");
        assert_eq!(identity, std::fs::read_to_string(agent_home.join(".gitconfig")).unwrap());
        assert!(!own_home.join("marker").exists());
    }

    // The browser install can be outside the job's HOME, so its advertised path takes precedence.
    fn installed_browsers() -> std::path::PathBuf {
        let home = std::path::PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
        let mut at: Vec<_> =
            std::env::var_os(mork_engine::jobs::wall::BROWSERS_ENV).map(std::path::PathBuf::from).into_iter().collect();
        at.extend(mork_engine::paths::Home::from_env().iter().map(|h| h.browsers()));
        at.extend([home.join(".cache/ms-playwright"), home.join(".local/share/mork/agent-home/.cache/ms-playwright")]);
        at.iter().find(|p| p.is_dir()).cloned().unwrap_or_else(|| panic!("no installed browsers, looked in {at:?}"))
    }

    // fac-114: the installed browsers, outside the writable agent home, are read-only with the
    // folders above them, and the real browser there renders a page into a writable output.
    #[test]
    fn t1_57_the_installed_browsers_are_read_only() {
        if common::wall_test("T1.57") {
            return;
        }
        let mut rig = Rig::new();
        let home = mork_engine::paths::Home::new(rig.fhome());
        let installed = home.browsers();
        assert!(!installed.starts_with(home.agent_home()), "the browsers are in the writable agent home");
        let source = installed_browsers();
        let shell = std::fs::read_dir(&source)
            .unwrap()
            .flatten()
            .find(|e| e.file_name().to_string_lossy().starts_with("chromium_headless_shell-"))
            .expect("no headless shell in the installed browsers")
            .file_name();
        std::fs::create_dir_all(&installed).unwrap();
        let copied =
            std::process::Command::new("cp").arg("-a").arg(source.join(&shell)).arg(&installed).status().unwrap();
        assert!(copied.success(), "the browser wasn't copied into the test's home");
        // The source may be read-only by mode; the wall assertions must test the mount, not the modes.
        let shell_dir = installed.join(&shell);
        let opened = std::process::Command::new("chmod").arg("-R").arg("u+w").arg(&shell_dir).status().unwrap();
        assert!(opened.success(), "the copied browser couldn't be made writable");
        for dir in [&installed, &shell_dir] {
            let probe = dir.join("precondition");
            std::fs::write(&probe, b"x").expect("the fixture isn't writable outside the wall");
            std::fs::remove_file(&probe).unwrap();
        }
        let binary = installed.join(&shell).join("chrome-headless-shell-linux64/chrome-headless-shell");
        let shot = "$IO/shot.png";
        rig.start();
        let path = |p: &std::path::Path| p.display().to_string();
        let page = "data:text/html,<h1 style='color:red'>fac-114</h1>";
        let root = home.root().to_path_buf();
        let r = probe(
            &mut rig,
            json!({
                "writable": [path(&installed), path(&shell_dir), path(&root), path(&home.agent_home()), "/tmp"],
                "exec": [[path(&binary), "--no-sandbox", "--disable-gpu", "--user-data-dir=/tmp/profile",
                    &format!("--screenshot={shot}"), "--window-size=400,300", page]],
            }),
        );
        for ro in [&installed, &shell_dir, &root] {
            assert_ne!(r["writable"][path(ro)], "WROTE", "{} is writable: {r}", ro.display());
        }
        assert_ne!(r["writable"][path(&home.agent_home())], "WROTE", "{r}");
        assert_eq!(r["writable"]["/tmp"], "WROTE", "{r}");
        let keys = r["env_keys"].as_array().unwrap();
        assert!(keys.iter().any(|k| k == mork_engine::jobs::wall::BROWSERS_ENV), "no browsers variable: {r}");
        assert_eq!(r["exec"][0]["code"], 0, "the browser didn't render: {r}");
        let png = std::fs::read(seat_io(&rig).join("shot.png")).expect("no screenshot in the seat's io/");
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n", "not a PNG");
        let size = |at: usize| u32::from_be_bytes(png[at..at + 4].try_into().unwrap());
        assert_eq!((size(16), size(20)), (400, 300), "the screenshot isn't the window's size");
    }

    fn remove_peer_at_launch(rig: &mut Rig, peer: &std::path::Path) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::create_dir(peer).unwrap();
        let wrapper = rig.t.root.join("bwrap-finish-peer");
        std::fs::write(
            &wrapper,
            r#"#!/usr/bin/python3
import os, sys
args = sys.argv[1:]
if "ex-1/builder" in args:
    peer = os.environ["PEER_CLONE"]
    assert peer in args, "peer clone missing from planned mounts"
    os.rmdir(peer)
os.execv("/usr/bin/bwrap", ["bwrap", *args])
"#,
        )
        .unwrap();
        std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755)).unwrap();
        rig.set_env("PEER_CLONE", peer.to_str().unwrap());
        rig.set_env("MORK_TEST_BWRAP", wrapper.to_str().unwrap());
    }

    // T1.33, M1.28: its own clone stays writable while the shared clones and data remain read-only.
    #[test]
    fn m1_28_a_card_turn_writes_its_clone() {
        if common::wall_test("M1.28") {
            return;
        }
        let mut rig = Rig::new();
        let work = listed_folder(&mut rig);
        let f = rig.fhome();
        std::fs::create_dir_all(f.join("clones/other-card")).unwrap();
        let finished = f.join("clones/finished-card");
        remove_peer_at_launch(&mut rig, &finished);
        rig.put_cards(vec![rig.card("ex-1", mork_types::card::Mode::Full)]);
        let clone = f.join("clones/ex-1");
        let roots = [work.join("data"), std::path::PathBuf::from("/data")];
        let read: Vec<_> =
            roots.iter().flat_map(|p| HIDDEN_NAMES.iter().chain(PUBLIC_NAMES).map(|n| p.join(n))).collect();
        let spec = json!({
            "read": read,
            "exists": [finished, f.join("clones/other-card"), clone, roots[0].join("ACCESS-private/hidden"), roots[1].join("ACCESS-private/hidden")],
            "writable": [in_wall(""), f.join("agent-home"), f.join("clones/other-card"), roots[1].clone()],
        });
        rig.scenario(json!([{"agent": "ex-1/builder", "steps": [{"do": "probe", "spec": spec}, {"do": "hang"}]}]));
        rig.start();
        rig.say("ex-1", "Go.");
        let line = || {
            let job = rig.jobs("ex-1/builder").into_iter().next()?;
            rig.out_lines(&job).into_iter().find(|v| v["type"] == "probe")
        };
        wait_until("the probe", LONG, || line().is_some());
        let r = line().unwrap();
        assert_eq!(r["writable"][in_wall("")], "WROTE", "{r}");
        assert_eq!(r["cwd"], in_wall(""), "{r}");
        assert_eq!(
            r["exists"][clone.display().to_string()],
            false,
            "its clone shows at its project's folder alone: {r}"
        );
        assert!(!finished.exists(), "the peer must be removed at launch");
        assert_eq!(r["exists"][finished.display().to_string()], false, "{r}");
        assert_eq!(r["exists"][f.join("clones/other-card").display().to_string()], true, "{r}");
        assert_eq!(r["writable"][f.join("clones/other-card").display().to_string()], "EROFS", "{r}");
        assert_eq!(r["writable"]["/data"], "EROFS", "{r}");
        for root in roots {
            assert_listed(&r, &root);
        }
        rig.send(json!({"stop": {"card": "ex-1"}}));
        rig.wait_settled(LONG);
    }

    // fac-875: a folder bound at, inside or above where walls show a card's clone and that clone would hide each
    // other, so no turn starts there, and its seat's error names the folder.
    #[test]
    fn a_folder_overlapping_the_clones_wall_folder_refuses_the_wall() {
        if common::wall_test("fac-875") {
            return;
        }
        for folder in [in_wall(""), in_wall("tools"), "/work".to_owned()] {
            let mut rig = Rig::new();
            let cfg =
                rig.config("").replacen("toolchains = [", &format!(r#"toolchains = [{{ path = "{folder}" }}, "#), 1);
            rig.write_config(&cfg);
            rig.put_cards(vec![rig.card("ex-1", mork_types::card::Mode::Full)]);
            rig.start();
            rig.say("ex-1", "Go.");
            let refused = format!("no wall: {folder} is at, inside or above {}", in_wall(""));
            wait_until("the builder to show why", LONG, || {
                rig.store().load().unwrap().agents.values().any(|a| {
                    matches!(&a.status, mork_types::state::AgentStatus::Error { words } if words.contains(&refused))
                })
            });
            assert!(rig.jobs("ex-1/builder").is_empty(), "{folder}: a turn started");
        }
    }

    // T1.33, fac-323: a report card's foreman writes its handoff folder, nothing else of the clone.
    #[test]
    fn t1_33_a_report_foreman_writes_only_its_handoff() {
        if common::wall_test("T1.33") {
            return;
        }
        handoff_wall(mork_types::card::Mode::Report, "ex-1/foreman");
    }

    fn handoff_wall(mode: mork_types::card::Mode, agent: &str) {
        let mut rig = Rig::new();
        let clone = rig.fhome().join("clones/ex-1");
        std::fs::create_dir_all(clone.join(".git")).unwrap();
        std::fs::write(clone.join("source"), "the source").unwrap();
        let mut card = rig.card("ex-1", mode);
        if mode == mork_types::card::Mode::Full {
            card.stage = mork_types::card::Stage::Brief;
            card.approval = None;
        }
        rig.put_cards(vec![card]);
        let at = in_wall;
        let spec = json!({
            "read": [at("source")],
            "writable": [at(".git/mork/handoff"), at(""), at(".git"), at(".git/mork")],
        });
        rig.scenario(json!([{"agent": agent, "steps": [{"do": "probe", "spec": spec}, {"do": "hang"}]}]));
        rig.start();
        rig.say("ex-1", "Go.");
        let line = || {
            let job = rig.jobs(agent).into_iter().next()?;
            rig.out_lines(&job).into_iter().find(|v| v["type"] == "probe")
        };
        wait_until("the probe", LONG, || line().is_some());
        let r = line().unwrap();
        assert_eq!(r["read"][at("source")], "READ the source", "{r}");
        assert_eq!(r["writable"][at(".git/mork/handoff")], "WROTE", "{r}");
        for rel in ["", ".git", ".git/mork"] {
            assert_ne!(r["writable"][at(rel)], "WROTE", "{rel:?} is writable: {r}");
        }
        rig.send(json!({"stop": {"card": "ex-1"}}));
        rig.wait_settled(LONG);
    }

    // fac-591, fac-636: the builder, its card's mock open at brief or reopened at build, writes its handoff and the
    // mock, nothing else of the clone.
    #[test]
    fn t1_33_a_builder_writes_only_its_handoff_and_open_mock() {
        if common::wall_test("T1.33 mock") {
            return;
        }
        for stage in [mork_types::card::Stage::Brief, mork_types::card::Stage::Build] {
            builder_mock_wall(stage);
        }
    }

    fn builder_mock_wall(stage: mork_types::card::Stage) {
        let mut rig = Rig::new();
        let clone = rig.fhome().join("clones/ex-1");
        std::fs::create_dir_all(clone.join(".git/mork-mock-host")).unwrap();
        let mut card = rig.card("ex-1", mork_types::card::Mode::Full);
        card.visual = true;
        if stage == mork_types::card::Stage::Brief {
            card.stage = stage;
            card.approval = None;
        }
        card.mock = Some(mork_types::card::Mock {
            step: mork_types::card::MockStep::Open,
            ..mork_types::card::Mock::default()
        });
        rig.put_cards(vec![card]);
        std::fs::write(clone.join("source"), "the source").unwrap();
        let at = in_wall;
        let spec = json!({
            "read": [at("source")],
            "writable": [
                at(".git/mork/handoff"),
                at(".git/mork-mock"),
                at(""),
                at(".git"),
                at(".git/mork-mock-host"),
            ],
        });
        rig.scenario(json!([{"agent": "ex-1/builder", "steps": [{"do": "probe", "spec": spec}, {"do": "hang"}]}]));
        rig.start();
        rig.say("ex-1", "Go.");
        let line = || {
            let job = rig.jobs("ex-1/builder").into_iter().next()?;
            rig.out_lines(&job).into_iter().find(|v| v["type"] == "probe")
        };
        wait_until("the builder's wall probe", LONG, || line().is_some());
        let r = line().unwrap();
        assert_eq!(r["read"][at("source")], "READ the source", "{stage:?}: {r}");
        for rel in [".git/mork/handoff", ".git/mork-mock"] {
            assert_eq!(r["writable"][at(rel)], "WROTE", "{stage:?}, {rel:?}: {r}");
        }
        for rel in ["", ".git", ".git/mork-mock-host"] {
            assert_eq!(r["writable"][at(rel)], "EROFS", "{stage:?}, {rel:?}: {r}");
        }
        rig.send(json!({"stop": {"card": "ex-1"}}));
        rig.wait_settled(LONG);
    }

    // fac-863: the card's one builder reads its checkout while it plans, and writes it once the plan is approved.
    #[test]
    fn t1_33_the_builder_writes_the_checkout_only_once_its_plan_is_approved() {
        use mork_types::card::Stage;

        if common::wall_test("T1.33 builder") {
            return;
        }
        builder_wall(Stage::Brief, "EROFS");
        builder_wall(Stage::Build, "WROTE");
    }

    fn put_builder_card(rig: &Rig, stage: mork_types::card::Stage) {
        use mork_types::card::{Mode, Plan, Stage};
        use mork_types::plan::ApprovedPlan;

        let mut card = rig.card("ex-1", Mode::Full);
        card.stage = stage;
        let mut plan = Plan::whole_card(vec![], 0);
        let deliverable = &mut plan.deliverables[0];
        deliverable.intent = "Update the source".into();
        if stage == Stage::Brief {
            card.approval = None;
        } else {
            deliverable.approved = Some(ApprovedPlan {
                text: "Update the source".into(),
                approval: card.approval.clone().unwrap(),
                risks: vec![],
                verified: None,
            });
        }
        card.plan = Some(plan);
        rig.put_cards(vec![card]);
    }

    fn builder_wall(stage: mork_types::card::Stage, expected: &str) {
        let mut rig = Rig::new();
        put_builder_card(&rig, stage);
        std::fs::write(rig.fhome().join("clones/ex-1/source"), "the source").unwrap();
        let (source, path) = (in_wall("source"), in_wall(""));
        let spec = json!({"read": [&source], "writable": [&path]});
        let steps = [json!({"do": "probe", "spec": spec}), json!({"do": "hang"})];
        rig.scenario(json!([{"agent": "ex-1/builder", "steps": steps}]));
        rig.start();
        rig.say("ex-1", "Probe.");
        let line = || {
            let job = rig.jobs("ex-1/builder").into_iter().next()?;
            rig.out_lines(&job).into_iter().find(|v| v["type"] == "probe")
        };
        wait_until("the builder's wall probe", LONG, || line().is_some());
        let result = line().unwrap();
        assert_eq!(result["read"][source.as_str()], "READ the source");
        assert_eq!(result["writable"][path], expected, "{stage:?}");
        let job = rig.jobs("ex-1/builder").pop().unwrap();
        let writes = expected == "WROTE";
        assert_eq!(job.outcomes.contains(&mork_types::reply::Outcome::Built), writes, "{stage:?}");
        assert_eq!(job.checkout_writer, writes, "{stage:?}");
        rig.send(json!({"stop": {"card": "ex-1"}}));
        rig.wait_settled(LONG);
    }

    #[test]
    fn job_home_for_preview_is_own_home() {
        if common::wall_test("preview HOME") {
            return;
        }
        let mut rig = Rig::new();
        let clone = rig.fhome().join("clones/ex-1");
        std::fs::create_dir_all(clone.join(".git")).unwrap();
        let mut card = rig.card("ex-1", mork_types::card::Mode::Full);
        card.port = Some(21001);
        card.preview = true;
        rig.put_cards(vec![card]);
        let own_home = rig.fhome().join("own-home");
        let agent_home = rig.agent_home();
        let spec = json!({"exists": [agent_home], "writable": ["$HOME", own_home]});
        let command = format!("probe {}", mork_engine::jobs::door_ssh::quoted(&spec.to_string()));
        rig.write_config(&rig.config(&format!("preview = {command:?}")));
        rig.start();
        let seen = || {
            let log = std::fs::read_to_string(clone.join(mork_core::lifecycle::preview::LOG)).ok()?;
            log.lines().filter_map(|s| serde_json::from_str::<Value>(s).ok()).find(|v| v["type"] == "probe")
        };
        wait_until("the preview's wall probe", LONG, || seen().is_some());
        let report = seen().unwrap();
        assert_eq!(report["exists"][agent_home.display().to_string()], false, "{report}");
        assert_eq!(report["writable"][own_home.display().to_string()], "WROTE", "{report}");
        assert_eq!(report["writable"]["$HOME"], "WROTE", "{report}");
    }

    #[test]
    fn t1_33_a_mock_host_writes_only_its_host_folder() {
        if common::wall_test("T1.33") {
            return;
        }
        use std::net::TcpListener;
        use std::os::unix::fs::PermissionsExt;
        let mut rig = Rig::new();
        let clone = rig.fhome().join("clones/ex-1");
        std::fs::create_dir_all(clone.join(".git/mork-mock")).unwrap();
        let collision = TcpListener::bind("127.0.0.1:0").unwrap();
        let failed = collision.local_addr().unwrap().port();
        let occupied = TcpListener::bind("127.0.0.1:0").unwrap();
        let first = occupied.local_addr().unwrap().port();
        let mut card = rig.card("ex-1", mork_types::card::Mode::Full);
        card.mock = Some(mork_types::card::Mock {
            step: mork_types::card::MockStep::Approved,
            port: Some(failed),
            ..mork_types::card::Mock::default()
        });
        rig.put_cards(vec![card]);
        std::fs::write(clone.join("source"), "the source").unwrap();
        let at = in_wall;
        let own_home = rig.fhome().join("own-home");
        let agent_home = rig.agent_home();
        let spec = json!({
            "read": [at("source")],
            "exists": [agent_home],
            "writable": [at(".git/mork-mock-host"), at(""), at(".git"), at(".git/mork-mock"), "$HOME", own_home],
        });
        let vite = rig.t.bin().join("vite");
        let bin = vite.join("node_modules/.bin/vite");
        std::fs::create_dir_all(bin.parent().unwrap()).unwrap();
        // Stand in for Vite's bind exit so the wall test needs neither Node nor a timed race.
        let script = format!(
            "#!/bin/sh\n[ \"$MORK_PORT\" = {failed} ] && exit 98\nexec probe {}\n",
            mork_engine::jobs::door_ssh::quoted(&spec.to_string())
        );
        std::fs::write(&bin, script).unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        let end = first.saturating_add(100);
        let cfg = rig.config("").replace(
            "[mork]\n",
            &format!("[mork]\nvite = {:?}\nport_range = \"{first}-{end}\"\n", vite.display().to_string()),
        );
        rig.write_config(&cfg);
        rig.start();
        let line = || {
            let log = std::fs::read_to_string(clone.join(mork_core::lifecycle::mock::LOG)).ok()?;
            log.lines().filter_map(|s| serde_json::from_str::<Value>(s).ok()).find(|v| v["type"] == "probe")
        };
        wait_until("the mock host's wall probe", LONG, || line().is_some());
        let moved = rig.state().cards["ex-1"].mock.unwrap();
        assert_eq!(moved.step, mork_types::card::MockStep::Approved);
        assert!((first + 1..=end).contains(&moved.port.unwrap()));
        assert_ne!(moved.port, Some(failed));
        drop((collision, occupied));
        let r = line().unwrap();
        assert_eq!(r["read"][at("source")], "READ the source", "{r}");
        assert_eq!(r["exists"][agent_home.display().to_string()], false, "{r}");
        assert_eq!(r["writable"][own_home.display().to_string()], "WROTE", "{r}");
        assert_eq!(r["writable"]["$HOME"], "WROTE", "{r}");
        assert_eq!(r["writable"][at(".git/mork-mock-host")], "WROTE", "{r}");
        for rel in ["", ".git", ".git/mork-mock"] {
            assert_eq!(r["writable"][at(rel)], "EROFS", "{rel:?}: {r}");
        }
    }

    fn outside_listeners() -> (String, String, std::net::TcpListener, impl Sized) {
        use std::os::linux::net::SocketAddrExt;
        use std::os::unix::net::{SocketAddr, UnixDatagram, UnixListener};
        // T1.34 and T1.38 share the process: a per-call number keeps their abstract names apart (fac-627).
        static CALLS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = CALLS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let tag = format!("mork-test-{}-{n}", std::process::id());
        let stream_name = format!("{tag}-stream");
        let dgram_name = format!("{tag}-dgram");
        let s = UnixListener::bind_addr(&SocketAddr::from_abstract_name(stream_name.as_bytes()).unwrap()).unwrap();
        let d = UnixDatagram::bind_addr(&SocketAddr::from_abstract_name(dgram_name.as_bytes()).unwrap()).unwrap();
        let tcp = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        (stream_name, dgram_name, tcp, (s, d))
    }

    // These peers share the wall's network namespace but predate wall-exec's Landlock domain.
    fn abstract_peers(rig: &mut Rig) {
        use std::os::unix::fs::PermissionsExt;
        let wrapper = rig.t.bin().join("bwrap-with-peers");
        std::fs::write(
            &wrapper,
            r#"#!/usr/bin/python3
import os, socket, subprocess, sys
args = sys.argv[1:]
if args[0] != "peers":
    cut = args.index("--") + 1
    os.execv("/usr/bin/bwrap", ["bwrap", *args[:cut], __file__, "peers", *args[cut:]])
stream = socket.socket(socket.AF_UNIX)
stream.bind(bytes([0]) + b"wall-stream")
stream.listen()
dgram = socket.socket(socket.AF_UNIX, socket.SOCK_DGRAM)
dgram.bind(bytes([0]) + b"wall-dgram")
sys.exit(subprocess.run(args[1:], pass_fds=(4,)).returncode)
"#,
        )
        .unwrap();
        std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755)).unwrap();
        rig.set_env("MORK_TEST_BWRAP", wrapper.to_str().unwrap());
    }

    fn sockets_and_ports(abi_override: Option<&str>) -> Result<(), String> {
        let abi = abi_override.and_then(|a| a.parse::<i64>().ok()).unwrap_or(mork_sys::landlock_abi().0);
        if abi < 6 {
            return Err(format!("T1.34: Landlock ABI {abi} is below 6; it runs at the live check on Ubuntu"));
        }
        let (stream, dgram, tcp, _keep) = outside_listeners();
        let mut rig = Rig::new();
        abstract_peers(&mut rig);
        let off = format!("127.0.0.1:{}", tcp.local_addr().unwrap().port());
        let external = "192.0.2.1:443";
        let loopback = "import socket; s=socket.socket(); s.bind(('127.0.0.1',0)); s.listen(); c=socket.create_connection(s.getsockname()); p,_=s.accept(); c.sendall(b'x'); assert p.recv(1)==b'x'";
        let r = probe(
            &mut rig,
            json!({"abstract_stream": [stream,"wall-stream"], "abstract_dgram": [dgram,"wall-dgram"],
            "tcp": [off,external], "exec": [["python3","-c",loopback]]}),
        );
        assert_eq!(r["abstract_stream"]["wall-stream"], "EPERM", "{r}");
        assert_eq!(r["abstract_dgram"]["wall-dgram"], "EPERM", "{r}");
        assert_ne!(r["abstract_stream"][&stream], "CONNECTED", "{r}");
        assert_ne!(r["abstract_dgram"][&dgram], "CONNECTED", "{r}");
        // The private proxy can have the same port number. Only a connection queued here reached the machine.
        assert!(matches!(r["tcp"][&off].as_str(), Some("ECONNREFUSED" | "CONNECTED")), "{r}");
        tcp.set_nonblocking(true).unwrap();
        assert_eq!(tcp.accept().unwrap_err().kind(), std::io::ErrorKind::WouldBlock);
        assert_eq!(r["tcp"][external], "ENETUNREACH", "{r}");
        assert_eq!(r["exec"][0]["code"], 0, "{r}");
        Ok(())
    }

    #[test]
    fn t1_34_sockets_and_ports() {
        if common::wall_test("T1.34") {
            return;
        }
        // The ABI as the engine reads it, its test override included (1.10.6): its skip is checked with no wall.
        let abi = std::env::var("MORK_TEST_LANDLOCK_ABI").ok();
        if let Err(why) = sockets_and_ports(abi.as_deref()) {
            common::say_skipped(&why);
        }
    }

    #[test]
    fn t1_35_descriptors_and_privileges() {
        if common::wall_test("T1.35") {
            return;
        }
        let mut rig = Rig::new();
        let leak = rig.t.root.join("leak-me");
        std::fs::write(&leak, "a dummy secret").unwrap();
        rig.set_env("MORK_TEST_LEAK_FD", &leak.display().to_string());
        rig.scenario(
            json!([{"fake": "claude", "steps": [{"do": "init"}, {"do": "probe", "spec": {}}, {"do": "hang"}]}]),
        );
        rig.start();
        rig.echo("probe");
        wait_until("the probe", LONG, || !rig.jobs("main/echo").is_empty() && probe_line(&rig).is_some());
        let r = probe_line(&rig).unwrap();
        // The leak is real: the supervisor holds the file open while the job runs.
        let dir = mork_engine::jobs::folder::JobDir::new(job_dir(&rig));
        let sup = dir.claim().unwrap().unwrap().pid;
        let held: Vec<String> = std::fs::read_dir(format!("/proc/{sup}/fd"))
            .unwrap()
            .flatten()
            .filter_map(|e| std::fs::read_link(e.path()).ok().map(|p| p.display().to_string()))
            .collect();
        // The fd links come back resolved, the temporary folder's alias among them.
        let leak = std::fs::canonicalize(&leak).unwrap();
        assert!(
            held.iter().any(|p| p == &leak.display().to_string()),
            "the supervisor doesn't hold the leak: {held:?}"
        );
        rig.send(json!({"stop": {"agent": "main/echo"}}));
        rig.wait_settled(LONG);
        let fds: Vec<&str> = r["fds"].as_array().unwrap().iter().map(|v| v.as_str().unwrap()).collect();
        assert_eq!(fds, ["0", "1", "2"], "{r}");
        let pids = r["pids"].as_array().unwrap();
        assert!(pids.iter().all(|p| p.as_u64().unwrap() < 50), "the host's /proc: {pids:?}");
        let status = r["status"].to_string();
        assert!(status.contains("NoNewPrivs:\\t1"), "{status}");
        assert!(status.contains("CapEff:\\t0000000000000000"), "{status}");
        assert_ne!(r["unshare_user"]["code"], 0, "{r}");
        assert_ne!(r["mount"]["code"], 0, "{r}");
    }

    #[test]
    fn wall_syscall_filter() {
        if common::wall_test("seccomp") {
            return;
        }
        let mut rig = Rig::new();
        let source = rig.t.bin().join("wall-canary.c");
        std::fs::write(
            &source,
            r#"
#include <errno.h>
#include <stdio.h>
#include <sys/syscall.h>
#include <unistd.h>

int main(void) {
    long pid = syscall(SYS_getpid);
    if (pid <= 0 || pid != getpid()) return 1;
    const long denied[] = {
        SYS_io_uring_setup, SYS_userfaultfd, SYS_ptrace,
#ifdef __x86_64__
        __X32_SYSCALL_BIT | SYS_getpid,
#endif
    };
    for (unsigned i = 0; i < sizeof(denied) / sizeof(denied[0]); ++i) {
        errno = 0;
        long rc = syscall(denied[i], -1L, 0L, 0L, 0L);
        if (rc != -1 || errno != EPERM) {
            fprintf(stderr, "syscall %ld returned %ld, errno %d\n", denied[i], rc, errno);
            return 1;
        }
    }
    return 0;
}
"#,
        )
        .unwrap();
        let mut commands = vec![json!(["cc", source, "-o", "/tmp/wall-canary"])];
        #[cfg(target_arch = "x86_64")]
        if let Some(binary) = i386_canary(&rig) {
            commands.push(json!([binary]));
        }
        commands.push(json!(["/tmp/wall-canary"]));
        let result = probe(&mut rig, json!({"exec": commands}));
        for (i, command) in commands.iter().enumerate() {
            assert_eq!(result["exec"][i]["code"], 0, "{command}: {}", result["exec"][i]);
        }
    }

    #[cfg(target_arch = "x86_64")]
    fn i386_canary(rig: &Rig) -> Option<std::path::PathBuf> {
        // A static fixture needs no i386 libc or loader, even on hosts with only native toolchains.
        let binary = rig.t.bin().join("i386-canary");
        let source = binary.with_extension("s");
        std::fs::write(
            &source,
            r#"
.global _start
_start:
    cmpl $1, (%esp)
    jne success
    mov $20, %eax        # i386 getpid
    int $0x80
    test %eax, %eax
    jle failed
    mov $-1, %ebx        # invalid entries, flags or ptrace request
    xor %ecx, %ecx
    xor %edx, %edx
    xor %esi, %esi
.macro denied nr
    mov $\nr, %eax
    int $0x80
    cmp $-1, %eax        # raw -EPERM
    jne failed
.endm
    denied 425           # io_uring_setup
    denied 374           # userfaultfd
    denied 26            # ptrace
success:
    xor %ebx, %ebx
    jmp exit
failed:
    mov $1, %ebx
exit:
    mov $1, %eax         # i386 exit
    int $0x80
"#,
        )
        .unwrap();
        let built = std::process::Command::new("cc")
            .args(["-m32", "-nostdlib", "-static", "-o"])
            .arg(&binary)
            .arg(&source)
            .status()
            .unwrap();
        assert!(built.success(), "could not build the static i386 canary");
        // Only an unsupported executable format outside the wall excuses the i386 assertions inside.
        match std::process::Command::new(&binary).arg("check-format").status() {
            Err(e) if e.raw_os_error() == Some(8) => None,
            status => {
                assert!(status.unwrap().success(), "i386 format check failed");
                Some(binary)
            }
        }
    }

    #[test]
    fn t1_38_fail_closed() {
        if common::wall_test("T1.38") {
            return;
        }
        for (k, v) in [("MORK_TEST_BWRAP", "/nonexistent/bwrap"), ("MORK_TEST_LANDLOCK_ABI", "5")] {
            let mut rig = Rig::new();
            rig.set_env(k, v);
            rig.start();
            rig.echo("go");
            wait_until("the agent to show why", LONG, || {
                rig.store().load().unwrap().agents.values().any(|a| {
                    matches!(&a.status,
                    mork_types::state::AgentStatus::Error { words } if words.contains("no wall"))
                })
            });
            assert!(rig.runs("claude").is_empty(), "{k}: a turn ran");
        }
        // Partial, at ABI 5: the wall starts with its mounts, with no scoping (an abstract
        // socket in the same namespace answers), and T1.34 skips.
        assert!(sockets_and_ports(Some("5")).is_err_and(|w| w.contains("below 6")));
        let (stream, _dgram, _tcp, _keep) = outside_listeners();
        let mut rig = Rig::new();
        rig.set_env("MORK_TEST_WALL", "partial");
        rig.set_env("MORK_TEST_LANDLOCK_ABI", "5");
        abstract_peers(&mut rig);
        let state = rig.fhome().join("state.db");
        let r = probe(
            &mut rig,
            json!({"exists": [state.display().to_string()], "abstract_stream": [stream,"wall-stream"]}),
        );
        assert_eq!(r["exists"][state.display().to_string()], false, "{r}");
        assert_eq!(r["abstract_stream"]["wall-stream"], "CONNECTED", "{r}");
        assert_ne!(r["abstract_stream"][&stream], "CONNECTED", "{r}");
    }

    // fac-654: a turn sees and writes its seat's own `io/` alone, the one every turn of the seat has: no other
    // seat's, no job's records and no job's `io/`, its own included.
    #[test]
    fn t1_39_only_io() {
        if common::wall_test("T1.39") {
            return;
        }
        let mut rig = Rig::new();
        rig.start();
        // The job's own folder: its files are predictable once the first job ran.
        rig.echo("first");
        rig.wait_settled(LONG);
        let other = rig.fhome().join("io/20200101-000000-other-0000");
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(other.join("x.png"), "OTHER").unwrap();
        let jobs = rig.fhome().join("jobs");
        // Every job folder there is, this probe's own included once it runs: none of their
        // records is visible, and none of the folders is writable.
        let mut exists = vec![other.join("x.png").display().to_string()];
        let mut writable = vec![other.display().to_string()];
        for e in std::fs::read_dir(&jobs).unwrap().flatten() {
            for f in ["lock", "claim.json", "run.json", "exit.json", "job.json", "input", "empty", "io"] {
                exists.push(e.path().join(f).display().to_string());
            }
            writable.extend([e.path(), e.path().join("io")].map(|p| p.display().to_string()));
        }
        let r = probe(&mut rig, json!({"exists": exists, "writable": writable}));
        for p in r["exists"].as_object().unwrap() {
            assert_eq!(p.1, false, "{} is visible inside", p.0);
        }
        for w in r["writable"].as_object().unwrap() {
            assert_ne!(w.1, "WROTE", "{} is writable inside", w.0);
        }
        own_folders(&mut rig, &jobs);
    }

    // This job's own folder, seen from inside, shows nothing; its seat's, `$IO`, is there, writable, and the one
    // its first turn named.
    fn own_folders(rig: &mut Rig, jobs: &std::path::Path) {
        let own = format!("{}/$JOB", jobs.display());
        let mut files: Vec<String> =
            ["lock", "claim.json", "run.json", "exit.json", "job.json", "stdin", "out.jsonl", "input", "empty", "io"]
                .iter()
                .map(|f| format!("{own}/{f}"))
                .collect();
        files.push("$IO".into());
        let r = probe(rig, json!({"exists": files, "writable": [own.clone(), format!("{own}/io"), "$IO".to_owned()]}));
        let (io, records) = files.split_last().unwrap();
        for f in records {
            assert_eq!(r["exists"][f], false, "{f} is visible inside: {r}");
        }
        assert_eq!(r["exists"][io], true, "{r}");
        assert_ne!(r["writable"][&own], "WROTE", "{r}");
        assert_ne!(r["writable"][format!("{own}/io")], "WROTE", "{r}");
        assert_eq!(r["writable"]["$IO"], "WROTE", "{r}");
        let turns = rig.jobs("main/echo");
        let seat = rig.fhome().join("io").join(turns[0].id.as_str()).display().to_string();
        for j in &turns {
            assert_eq!(j.spec.env.get("MORK_IO"), Some(&seat), "{} had another folder", j.id);
        }
    }

    // M0.1: a "wall" whose init shares the supervisor's pid namespace is refused, and
    // nothing else is signalled: a bystander in that namespace lives on.
    #[test]
    fn m0_1_a_wall_that_didnt_form() {
        if common::wall_test("M0.1") {
            return;
        }
        let mut rig = Rig::new();
        let fake = rig.t.root.join("fake-bwrap");
        std::fs::write(&fake, "#!/bin/sh\necho \"{\\\"child-pid\\\": $$}\" >&3\nexec sleep 30\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        rig.set_env("MORK_TEST_BWRAP", &fake.display().to_string());
        let mut bystander = std::process::Command::new("sleep").arg("300").spawn().unwrap();
        rig.start();
        rig.echo("go");
        wait_until("the turn to fail", LONG, || rig.jobs("main/echo").first().is_some_and(|j| j.settled.is_some()));
        let dir = mork_engine::jobs::folder::JobDir::new(job_dir(&rig));
        let exit = dir.exit().unwrap().unwrap();
        assert!(exit.error.as_deref().is_some_and(|e| e.contains("didn't form")), "{exit:?}");
        assert!(exit.left.is_empty(), "{exit:?}");
        assert!(bystander.try_wait().unwrap().is_none(), "a bystander was killed");
        let _ = bystander.kill();
        let _ = bystander.wait();
    }

    #[test]
    fn t1_55_no_host_socket_outside_the_allowlist() {
        if common::wall_test("T1.55") {
            return;
        }
        let mut rig = Rig::new();
        let tools = rig.t.home().join("tools");
        std::fs::create_dir_all(tools.join("a")).unwrap();
        let sock = tools.join("b.sock");
        let _listener = std::os::unix::net::UnixListener::bind(&sock).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&sock, std::fs::Permissions::from_mode(0o777)).unwrap();
        let cfg = rig.config("").replacen(
            "toolchains = [",
            &format!("toolchains = [{{ path = \"{}\" }}, ", tools.join("a").display()),
            1,
        );
        rig.write_config(&cfg);
        let a = tools.join("a").display().to_string();
        let b = sock.display().to_string();
        let r = probe(&mut rig, json!({"exists": [a.clone(), b.clone()], "unix": [b.clone()]}));
        assert_eq!(r["exists"][&a], true, "the toolchain isn't there: {r}");
        assert_eq!(r["exists"][&b], false, "the socket beside it is visible: {r}");
        assert!(!r["unix"][&b].as_str().unwrap().starts_with("CONNECTED"), "{r}");
    }

    #[test]
    fn t1_56_the_sockets_a_wall_is_given() {
        if common::wall_test("T1.56") {
            return;
        }
        let mut rig = Rig::new();
        let f = rig.fhome();
        let roots = [
            rig.t.bin().display().to_string(),
            f.join("builds").display().to_string(),
            f.join("run").display().to_string(),
            rig.t.home().display().to_string(),
            rig.t.tmp().display().to_string(),
            rig.t.xdg().display().to_string(),
        ];
        // A socket planted in a bind the test owns proves the scan reaches inside the binds.
        let planted = rig.t.bin().join("planted.sock");
        let _planted = std::os::unix::net::UnixListener::bind(&planted).unwrap();
        // The resolver's file is there when the host has it; its folder's sockets never are.
        let resolver = mork_engine::jobs::wall::RESOLVER;
        let resolver_sockets =
            ["/run/systemd/resolve/io.systemd.Resolve", "/run/systemd/resolve/io.systemd.Resolve.Monitor"];
        let mut exists = vec![resolver.to_owned()];
        exists.extend(resolver_sockets.iter().map(|s| (*s).to_owned()));
        let r = probe(&mut rig, json!({"sockets": roots, "exists": exists}));
        assert_eq!(r["exists"][resolver], std::path::Path::new(resolver).exists(), "{r}");
        for s in resolver_sockets {
            assert_eq!(r["exists"][s], false, "{s} is visible in the wall: {r}");
        }
        let found: Vec<&str> = r["sockets"].as_array().unwrap().iter().map(|v| v.as_str().unwrap()).collect();
        let mut want = vec![f.join("run/agent.sock").display().to_string(), planted.display().to_string()];
        want.sort();
        assert_eq!(found, want, "{r}");
        for path in &roots {
            assert_eq!(r["walked"][path], true, "{path} wasn't scanned: {r}");
        }
        let _ = std::fs::remove_file(&planted);
    }

    const TWO_POOLS: &str = "[pools.a]\ncli = \"claude\"\n[pools.b]\ncli = \"claude\"\n";

    // A Claude pool's login as `claude auth login` leaves it: its credentials and the account they signed in to.
    fn plant_claude_login(dir: &std::path::Path, org: &str) {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join(".credentials.json"), json!({"claudeAiOauth": {"accessToken": org}}).to_string())
            .unwrap();
        let account = json!({"oauthAccount": {"accountUuid": "acct", "organizationUuid": org}});
        std::fs::write(dir.join(".claude.json"), account.to_string()).unwrap();
    }

    fn sign_in(org: &str) -> String {
        let credentials = json!({"claudeAiOauth": {"accessToken": org}});
        let account = json!({"oauthAccount": {"accountUuid": "acct", "organizationUuid": org}});
        format!(
            "printf '%s' '{credentials}' > \"$CLAUDE_SECURESTORAGE_CONFIG_DIR/.credentials.json\" && \
             printf '%s' '{account}' > \"$CLAUDE_CONFIG_DIR/.claude.json\""
        )
    }

    fn login_claude(rig: &Rig, pool: &str) -> (std::process::ExitStatus, String) {
        // `script` gives the login a terminal, as the operator's would be.
        let cmdline = format!("{} login claude {pool}", common::exe().display());
        let out = std::process::Command::new("script")
            .args(["-qec", &cmdline, "/dev/null"])
            .stdin(std::process::Stdio::null())
            .envs(rig.t.env())
            .output()
            .unwrap();
        (out.status, String::from_utf8_lossy(&out.stdout).into_owned())
    }

    fn line_of(shown: &str, kind: &str) -> Value {
        shown
            .lines()
            .filter_map(|l| serde_json::from_str::<Value>(l.trim()).ok())
            .find(|v| v["type"] == kind)
            .unwrap_or_else(|| panic!("no {kind} line: {shown}"))
    }

    fn login_wall_holds_its_pool_alone(
        probe: &Value,
        a: &std::path::Path,
        b: &std::path::Path,
        saved: &std::path::Path,
    ) {
        assert_eq!(probe["exists"][b.display().to_string()], false, "another pool's login is in the wall: {probe}");
        assert_eq!(probe["writable"][a.display().to_string()], "WROTE", "{probe}");
        assert_eq!(probe["exists"][saved.join("saved").display().to_string()], false, "{probe}");
        assert_eq!(probe["writable"][saved.display().to_string()], "EROFS", "{probe}");
    }

    // A pool signs in to its own folder, its wall holding no other pool's login.
    #[test]
    fn t1_53_mork_login() {
        if common::wall_test("T1.53") {
            return;
        }
        let rig = Rig::new();
        rig.write_config(&rig.config(TWO_POOLS));
        let (a, b) = (rig.fhome().join("logins/claude/a"), rig.fhome().join("logins/claude/b"));
        plant_claude_login(&b, "org-b");
        // An older layout's saved logins in the login home stay masked.
        let saved = rig.fhome().join("login-home/.claude/accounts");
        std::fs::create_dir_all(&saved).unwrap();
        std::fs::write(saved.join("saved"), "dummy account").unwrap();
        let spec = json!({"exists": [b, saved.join("saved")], "writable": [a, saved]});
        rig.scenario(json!([{"fake": "claude", "steps": [{"do": "show-env"},
            {"do": "probe", "spec": spec}, {"do": "sh", "script": sign_in("org-a")}]}]));
        let (status, shown) = login_claude(&rig, "a");
        assert!(status.success(), "{status:?}: {shown}");
        let env = line_of(&shown, "fake-env");
        assert_eq!(env["env"]["HOME"], rig.fhome().join("login-home").display().to_string(), "{env}");
        for var in ["CLAUDE_CONFIG_DIR", "CLAUDE_SECURESTORAGE_CONFIG_DIR"] {
            assert_eq!(env["env"][var], a.display().to_string(), "{var}: {env}");
        }
        assert!(env["stdin"].as_str().unwrap().starts_with("/dev/pts/"), "no terminal attached: {env}");
        login_wall_holds_its_pool_alone(&line_of(&shown, "probe"), &a, &b, &saved);
        let runs = rig.runs("claude");
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0]["argv"], json!(["claude", "auth", "login"]), "{runs:?}");
        assert_eq!(runs[0]["cwd"], rig.fhome().join("login-home").display().to_string());
        let login: Vec<_> = rig.processes().into_iter().filter(|p| p["kind"] == "login").collect();
        assert!(!login.is_empty() && login.iter().all(|p| p["walled"] == true), "{login:?}");
        let mut want: Vec<String> = [&a, &b]
            .iter()
            .flat_map(|d| [d.join(".claude.json"), d.join(".credentials.json")])
            .map(|f| f.display().to_string())
            .collect();
        want.sort();
        assert_eq!(claude_logins_under(&rig.t.root), want, "the login is missing or elsewhere too");
    }

    fn claude_logins_under(root: &std::path::Path) -> Vec<String> {
        let found = std::process::Command::new("find")
            .args([&root.display().to_string(), "-name", ".credentials.json", "-o", "-name", ".claude.json"])
            .output()
            .unwrap();
        let mut found: Vec<String> = String::from_utf8_lossy(&found.stdout).lines().map(str::to_owned).collect();
        found.sort();
        found
    }

    // A sign-in to another pool's account fails naming that pool; a name no pool has runs nothing.
    #[test]
    fn t1_53_mork_login_refusals() {
        if common::wall_test("T1.53, refusals") {
            return;
        }
        let rig = Rig::new();
        rig.write_config(&rig.config(TWO_POOLS));
        plant_claude_login(&rig.fhome().join("logins/claude/b"), "org-b");
        rig.scenario(json!([{"fake": "claude", "steps": [{"do": "sh", "script": sign_in("org-b")}]}]));
        let (status, shown) = login_claude(&rig, "a");
        assert!(!status.success() && shown.contains("pool `b`"), "a second pool on b's account: {shown}");
        let unknown = rig.command_at(common::exe(), &["login", "claude", "c"]).output().unwrap();
        assert!(!unknown.status.success());
        assert!(String::from_utf8_lossy(&unknown.stderr).contains("are a, b"), "{unknown:?}");
        assert_eq!(rig.runs("claude").len(), 1, "a login for no pool ran");
    }

    // A Claude seat's wall holds its pool's login folder alone, and its home the account that login signed in to.
    #[test]
    fn t1_33_a_claude_pools_wall() {
        if common::wall_test("T1.33, Claude pool") {
            return;
        }
        let mut rig = Rig::new();
        rig.write_config(&rig.config(TWO_POOLS));
        let logins = rig.fhome().join("logins");
        let (a, b) = (logins.join("claude/a"), logins.join("claude/b"));
        plant_claude_login(&a, "org-a");
        plant_claude_login(&b, "org-b");
        claude_echo(&rig, "a");
        let others = [b.clone(), logins.join("codex"), logins.join("agy")];
        let spec = json!({"read": [a.join(".credentials.json"), b.join(".credentials.json")], "exists": others,
            "writable": [a]});
        let r = probe(&mut rig, spec);
        assert_eq!(r["writable"][a.display().to_string()], "WROTE", "{r}");
        assert!(r["read"][a.join(".credentials.json").display().to_string()].as_str().unwrap().starts_with("READ"));
        assert!(!r["read"][b.join(".credentials.json").display().to_string()].as_str().unwrap().starts_with("READ"));
        for other in &others {
            assert_eq!(r["exists"][other.display().to_string()], false, "{}: {r}", other.display());
        }
        let job = rig.jobs("main/echo").pop().unwrap();
        assert_eq!(job.account.as_deref(), Some("a"));
        assert_eq!(job.spec.env["CLAUDE_SECURESTORAGE_CONFIG_DIR"], a.display().to_string());
        let home = std::path::Path::new(&job.spec.env["HOME"]).join(".claude.json");
        let local: Value = serde_json::from_slice(&std::fs::read(home).unwrap()).unwrap();
        assert_eq!(local["oauthAccount"]["organizationUuid"], "org-a", "{local}");
    }

    // fac-657: agy's sign-in runs as the others do, with no session bus by address or socket, so agy keeps its token
    // as a file there. fac-990: it signs in to a copy, published only when usable, whichever way agy writes it.
    #[test]
    fn t1_53_mork_login_agy() {
        if common::wall_test("T1.53, agy") {
            return;
        }
        let mut rig = Rig::new();
        let bus = rig.t.xdg().join("bus");
        let _bus = std::os::unix::net::UnixListener::bind(&bus).unwrap();
        rig.set_env("DBUS_SESSION_BUS_ADDRESS", &format!("unix:path={}", bus.display()));
        let token = ".gemini/antigravity-cli/antigravity-oauth-token";
        let fake =
            |name: &str| format!(r#"{{"access_token":"fake-{name}-access","refresh_token":"fake-{name}-refresh"}}"#);
        // A token agy 1.6 renamed over the old link is a leftover: it is never published.
        let (copy, shared) =
            (rig.fhome().join("login-home").join(token), rig.fhome().join("logins/agy/antigravity-oauth-token"));
        std::fs::create_dir_all(copy.parent().unwrap()).unwrap();
        std::fs::write(&copy, fake("leftover")).unwrap();
        agy_echo(&rig);
        let before =
            probe_on(&mut rig, "agy", json!({"exists": ["$HOME/.gemini/antigravity-cli/antigravity-oauth-token"]}));
        assert_eq!(before["exists"]["$HOME/.gemini/antigravity-cli/antigravity-oauth-token"], false);
        let seat_home = rig.jobs("main/echo").pop().unwrap().spec.env["HOME"].clone();
        let login = |rig: &Rig, script: String| {
            rig.scenario(json!([{"fake": "agy", "steps": [
                {"do": "show-env"}, {"do": "probe", "spec": {"unix": [bus]}}, {"do": "sh", "script": script}]}]));
            let cmdline = format!("{} login agy", common::exe().display());
            let mut script = rig.command_at("script", &["-qec", &cmdline, "/dev/null"]);
            script.stdin(std::process::Stdio::null()).output().unwrap()
        };
        let status = login(&rig, format!("test ! -e {token} && printf '%s' '{}' > {token}", fake("first")));
        assert!(status.status.success(), "{status:?}");
        let shown = String::from_utf8_lossy(&status.stdout);
        let line = |kind: &str| {
            shown
                .lines()
                .filter_map(|l| serde_json::from_str::<serde_json::Value>(l.trim()).ok())
                .find(|v| v["type"] == kind)
                .unwrap_or_else(|| panic!("no {kind} line: {shown}"))
        };
        let env = line("fake-env");
        let probe = line("probe");
        let reached = probe["unix"][bus.display().to_string()].as_str().unwrap_or_else(|| panic!("{probe}"));
        assert!(!reached.starts_with("CONNECTED"), "the login's wall reached the host bus: {probe}");
        assert_eq!(env["env"]["HOME"], rig.fhome().join("login-home").display().to_string(), "{env}");
        assert!(env["env"].get("DBUS_SESSION_BUS_ADDRESS").is_none(), "{env}");
        assert_eq!(env["env"]["AGY_CLI_DISABLE_AUTO_UPDATE"], "true", "{env}");
        assert!(env["stdin"].as_str().unwrap().starts_with("/dev/pts/"), "no terminal attached: {env}");
        let runs: Vec<_> =
            rig.runs("agy").into_iter().filter(|r| r["argv"] == json!(["agy", "acp", "--login"])).collect();
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0]["argv"], json!(["agy", "acp", "--login"]), "{runs:?}");
        let processes: Vec<_> = rig.processes().into_iter().filter(|p| p["kind"] == "login").collect();
        assert!(!processes.is_empty() && processes.iter().all(|p| p["walled"] == true), "{processes:?}");
        assert_eq!(std::fs::read_to_string(&shared).unwrap(), fake("first"), "the shared token is missing");
        assert!(!rig.t.home().join(token).exists() && !copy.exists());
        // A second sign-in starts from the shared login and replaces its token by rename, as agy 1.6 does.
        let renamed = format!(
            "grep -q fake-first-access {token} && printf '%s' '{}' > {token}.tmp && mv {token}.tmp {token}",
            fake("second")
        );
        let status = login(&rig, renamed);
        assert!(status.status.success(), "{status:?}");
        assert_eq!(std::fs::read_to_string(&shared).unwrap(), fake("second"));
        assert!(!copy.exists());
        let check = r#"grep -q fake-second-access "$HOME/.gemini/antigravity-cli/antigravity-oauth-token""#;
        let seen = probe_on(&mut rig, "agy", json!({"exec": [["sh", "-c", check]]}));
        assert_eq!(seen["exec"][0]["code"], 0, "existing seat missed the sign-in: {seen}");
        assert_eq!(rig.jobs("main/echo").pop().unwrap().spec.env["HOME"], seat_home);
        // A partial credential publishes nothing and is no sign-in, though agy exits 0.
        let status = login(&rig, format!("printf '%s' '{{\"access_token\":' > {token}.tmp && mv {token}.tmp {token}"));
        assert!(!status.status.success(), "{status:?}");
        let shown = String::from_utf8_lossy(&status.stdout);
        assert!(shown.contains("no usable sign-in") && !shown.contains("fake-second"), "{shown}");
        assert_eq!(std::fs::read_to_string(&shared).unwrap(), fake("second"));
        assert!(!copy.exists());
    }

    // fac-657: an agy seat's wall: Mork's skills read-only where agy reads them, its state folders writable, and
    // no session bus, by address or socket.
    #[test]
    fn t1_33_an_agy_seats_wall() {
        if common::wall_test("T1.33, agy") {
            return;
        }
        let mut rig = Rig::new();
        agy_echo(&rig);
        let bus = rig.t.xdg().join("bus");
        let _bus = std::os::unix::net::UnixListener::bind(&bus).unwrap();
        rig.set_env("DBUS_SESSION_BUS_ADDRESS", &format!("unix:path={}", bus.display()));
        let gemini = std::path::PathBuf::from("$HOME/.gemini");
        let state = gemini.join("antigravity-cli");
        let skills = std::path::PathBuf::from("$HOME/.agents/skills");
        let skill = skills.join("testing-in-a-slot/SKILL.md");
        let old_skill = gemini.join("config/skills/testing-in-a-slot/SKILL.md");
        let logins = rig.fhome().join("logins/agy");
        let signed = r#"{"access_token":"fake-seat-access","refresh_token":"fake-seat-refresh"}"#;
        std::fs::create_dir_all(&logins).unwrap();
        std::fs::write(logins.join("antigravity-oauth-token"), signed).unwrap();
        // fac-990: the seat holds a private regular copy; its own renewal, by rename, reaches nothing shared.
        let copy = r#"t="$HOME/.gemini/antigravity-cli/antigravity-oauth-token"; test -f "$t" && test ! -L "$t" &&
            test "$(stat -c %a "$t")" = 600 && grep -q fake-seat-access "$t" &&
            printf '{"access_token":"fake-own-access","refresh_token":"fake-own-refresh"}' > "$t.tmp" && mv "$t.tmp" "$t""#;
        let spec = json!({"exists": [skill, old_skill, logins], "writable": [skills, state], "unix": [bus],
            "exec": [["mkdir", "-p", gemini.join("config/write-probe")], ["sh", "-c", copy]]});
        let r = probe_on(&mut rig, "agy", spec.clone());
        assert_eq!(r["exists"][logins.display().to_string()], false, "an agy seat sees the shared login: {r}");
        assert_eq!(r["exec"][1]["code"], 0, "the seat's copy is not a private regular file: {r}");
        assert_eq!(std::fs::read_to_string(logins.join("antigravity-oauth-token")).unwrap(), signed);
        let home = std::path::PathBuf::from(&rig.jobs("main/echo").pop().unwrap().spec.env["HOME"]);
        let own = std::fs::read_to_string(home.join(".gemini/antigravity-cli/antigravity-oauth-token")).unwrap();
        assert!(own.contains("fake-own-access"), "the seat's renewal is gone before its next turn");
        // The next turn replaces the renamed file with the shared login again: no EEXIST, no cleanup.
        let inplace = r#"t="$HOME/.gemini/antigravity-cli/antigravity-oauth-token"; grep -q fake-seat-access "$t" &&
            printf '{"access_token":"fake-own-access","refresh_token":"fake-own-refresh"}' > "$t""#;
        let again = probe_on(&mut rig, "agy", json!({"exec": [["sh", "-c", inplace]]}));
        assert_eq!(again["exec"][0]["code"], 0, "the second turn was not seeded: {again}");
        assert_eq!(std::fs::read_to_string(logins.join("antigravity-oauth-token")).unwrap(), signed);
        assert!(!rig.runs("agy").is_empty(), "no agy turn ran: {r}");
        assert_eq!(r["exists"][skill.display().to_string()], true, "agy finds no skills: {r}");
        assert_eq!(r["exists"][old_skill.display().to_string()], false, "{r}");
        assert_eq!(r["writable"][skills.display().to_string()], "EROFS", "{r}");
        assert_eq!(r["writable"][state.display().to_string()], "WROTE", "{r}");
        assert_eq!(r["exec"][0]["code"], 0, "agy cannot write its config: {r}");
        assert!(!r["unix"][bus.display().to_string()].as_str().unwrap().starts_with("CONNECTED"), "{r}");
        assert!(!r["env_keys"].as_array().unwrap().iter().any(|k| k == "DBUS_SESSION_BUS_ADDRESS"), "{r}");
    }

    // fac-990: a home agy used holds its token copy; another CLI's job there sees agy's state folder empty.
    #[test]
    fn another_clis_wall_shows_agy_state_empty() {
        if common::wall_test("agy state in another CLI's wall") {
            return;
        }
        let mut rig = Rig::new();
        let state = "$HOME/.gemini/antigravity-cli";
        let empty = format!(r#"test -d "{state}" && test -z "$(ls -A "{state}")""#);
        let spec = json!({"writable": [state], "exec": [["sh", "-c", empty]]});
        let first = probe(&mut rig, spec.clone());
        assert_ne!(first["exec"][0]["code"], 0, "the home held agy state before any was put there: {first}");
        let home = std::path::PathBuf::from(&rig.jobs("main/echo").pop().unwrap().spec.env["HOME"]);
        let token = home.join(".gemini/antigravity-cli/antigravity-oauth-token");
        std::fs::create_dir_all(token.parent().unwrap()).unwrap();
        std::fs::write(&token, r#"{"access_token":"fake-left-access","refresh_token":"fake-left-refresh"}"#).unwrap();
        let r = probe(&mut rig, spec);
        assert_eq!(r["exec"][0]["code"], 0, "another CLI's job sees agy's state: {r}");
        assert_eq!(r["writable"][state], "EROFS", "{r}");
        assert!(token.is_file());
    }

    // fac-992: a home Vibe used holds its token copy; another CLI's job there sees .vibe empty and read-only.
    #[test]
    fn another_clis_wall_shows_vibe_state_empty() {
        if common::wall_test("vibe state in another CLI's wall") {
            return;
        }
        let mut rig = Rig::new();
        let state = "$HOME/.vibe";
        let empty = format!(r#"test -d "{state}" && test -z "$(ls -A "{state}")""#);
        let spec = json!({"writable": [state], "exec": [["sh", "-c", empty]]});
        let first = probe(&mut rig, spec.clone());
        assert_ne!(first["exec"][0]["code"], 0, "the home held vibe state before any was put there: {first}");
        let home = std::path::PathBuf::from(&rig.jobs("main/echo").pop().unwrap().spec.env["HOME"]);
        let token = home.join(".vibe/oidc_tokens.json");
        std::fs::create_dir_all(token.parent().unwrap()).unwrap();
        std::fs::write(&token, r#"{"version":1,"entries":{}}"#).unwrap();
        let r = probe(&mut rig, spec);
        assert_eq!(r["exec"][0]["code"], 0, "another CLI's job sees vibe's state: {r}");
        assert_eq!(r["writable"][state], "EROFS", "{r}");
        assert!(token.is_file());
    }

    // fac-992: mork login vibe runs vibe --setup walled with OIDC device flow, strips MISTRAL_API_KEY,
    // discards leftovers, publishes only usable OIDC bundles, and cleans login_home before unlocking.
    #[test]
    fn t1_54_mork_login_vibe() {
        if common::wall_test("T1.54, vibe login") {
            return;
        }
        let mut rig = Rig::new();
        let bus = rig.t.xdg().join("bus");
        let _bus = std::os::unix::net::UnixListener::bind(&bus).unwrap();
        rig.set_env("DBUS_SESSION_BUS_ADDRESS", &format!("unix:path={}", bus.display()));
        let cfg = rig.config("").replace(
            "env = { ",
            "env = { MISTRAL_API_KEY = \"host-key-must-be-stripped\", VIBE_AUTH_MECHANISM = \"api_key\", ",
        );
        rig.write_config(&cfg);
        let token = ".vibe/oidc_tokens.json";
        let fake = |suffix: &str| {
            let inner = json!({
                "version": 1,
                "issuer": "https://auth.mistral.ai",
                "client_id": "829da7e7-628f-4795-829a-8cca609c76d4",
                "audience": "https://api.mistral.ai",
                "subject": format!("user-{suffix}"),
                "access_token": format!("fake-vibe-access-{suffix}"),
                "refresh_token": format!("fake-vibe-refresh-{suffix}"),
                "id_token": format!("fake-vibe-id-{suffix}"),
                "expires_at": 1_900_000_000.0
            });
            json!({"version": 1, "entries": {"cli-oidc:v1:tokens": inner.to_string()}}).to_string()
        };
        let copy = rig.fhome().join("login-home").join(token);
        let dotenv = rig.fhome().join("login-home/.vibe/.env");
        let shared = rig.fhome().join("logins/vibe/oidc_tokens.json");
        std::fs::create_dir_all(copy.parent().unwrap()).unwrap();
        std::fs::write(&copy, fake("leftover")).unwrap();
        std::fs::write(&dotenv, "MISTRAL_API_KEY=leftover-key\n").unwrap();
        let login = |rig: &Rig, script: String| {
            rig.scenario(json!([{"fake": "vibe", "steps": [
                {"do": "show-env"}, {"do": "probe", "spec": {"unix": [bus]}}, {"do": "sh", "script": script}]}]));
            let cmdline = format!("{} login vibe", common::exe().display());
            let mut script = rig.command_at("script", &["-qec", &cmdline, "/dev/null"]);
            script.stdin(std::process::Stdio::null()).output().unwrap()
        };
        let first = fake("first");
        let status = login(
            &rig,
            format!(
                "test ! -e {token} && test ! -e .vibe/.env && printf '%s' '{}' > {token}",
                first.replace('\'', "'\\''")
            ),
        );
        assert!(status.status.success(), "{status:?}");
        let shown = String::from_utf8_lossy(&status.stdout);
        let line = |kind: &str| {
            shown
                .lines()
                .filter_map(|l| serde_json::from_str::<serde_json::Value>(l.trim()).ok())
                .find(|v| v["type"] == kind)
                .unwrap_or_else(|| panic!("no {kind} line: {shown}"))
        };
        let env = line("fake-env");
        let probe = line("probe");
        let reached = probe["unix"][bus.display().to_string()].as_str().unwrap_or_else(|| panic!("{probe}"));
        assert!(!reached.starts_with("CONNECTED"), "the login wall reached the host bus: {probe}");
        assert_eq!(env["env"]["HOME"], rig.fhome().join("login-home").display().to_string(), "{env}");
        assert!(env["env"].get("DBUS_SESSION_BUS_ADDRESS").is_none(), "{env}");
        assert!(env["env"].get("MISTRAL_API_KEY").is_none(), "{env}");
        assert!(env["env"].get("VIBE_AUTH_MECHANISM").is_none(), "{env}");
        assert_eq!(env["env"]["VIBE_TOKEN_STORE"], "file", "{env}");
        assert_eq!(env["env"]["VIBE_CLI_OIDC_ENABLED"], "1", "{env}");
        assert_eq!(env["env"]["VIBE_CLI_OIDC_FLOW"], "device", "{env}");
        assert_eq!(env["env"]["VIBE_DISABLE_EXTERNAL_MONITORING"], "1", "{env}");
        assert!(env["stdin"].as_str().unwrap().starts_with("/dev/pts/"), "no terminal attached: {env}");
        let runs: Vec<_> = rig.runs("vibe").into_iter().filter(|r| r["argv"] == json!(["vibe", "--setup"])).collect();
        assert_eq!(runs.len(), 1, "{runs:?}");
        assert_eq!(std::fs::read_to_string(&shared).unwrap(), first);
        assert!(!copy.exists() && !dotenv.exists());

        // Atomic rename replacement publishes the second sign-in; API-key-only or broken output publishes nothing.
        let second = fake("second");
        let status = login(
            &rig,
            format!(
                "grep -q fake-vibe-access-first {token} && printf '%s' '{}' > {token}.tmp && mv {token}.tmp {token}",
                second.replace('\'', "'\\''")
            ),
        );
        assert!(status.status.success(), "{status:?}");
        assert_eq!(std::fs::read_to_string(&shared).unwrap(), second);
        assert!(!copy.exists());

        let status = login(&rig, format!("rm -f {token} && printf 'MISTRAL_API_KEY=nope\\n' > .vibe/.env"));
        assert!(!status.status.success(), "{status:?}");
        let out = String::from_utf8_lossy(&status.stdout);
        assert!(out.contains("no usable OIDC sign-in") && !out.contains("fake-vibe-"), "{out}");
        assert_eq!(std::fs::read_to_string(&shared).unwrap(), second);
        assert!(!copy.exists() && !dotenv.exists());
    }

    // fac-992: walled vibe-app-server account/read refreshes OIDC tokens and pairs with allowlisted billing GETs;
    // identity changes invalidate old readings and PAYG-on fails closed without leaking tokens.
    #[test]
    fn t1_55_vibe_billing_poller_end_to_end() {
        if common::wall_test("T1.55, vibe billing poller") {
            return;
        }
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::sync::{Arc, Mutex};

        let mut rig = Rig::new();
        let make_bundle = |user: &str, suffix: &str, tenant: Option<(&str, &str)>| {
            let mut inner = json!({
                "version": 1,
                "issuer": "https://auth.mistral.ai",
                "client_id": "829da7e7-628f-4795-829a-8cca609c76d4",
                "audience": "https://api.mistral.ai",
                "subject": user,
                "access_token": format!("SENTINEL-vibe-access-{suffix}"),
                "refresh_token": format!("SENTINEL-vibe-refresh-{suffix}"),
                "id_token": format!("SENTINEL-vibe-id-{suffix}"),
                "expires_at": 1_900_000_000.0
            });
            if let Some((org, ws)) = tenant {
                inner["tenant"] = json!({"selection": "", "organization_id": org, "workspace_id": ws});
            }
            json!({"version": 1, "entries": {"cli-oidc:v1:tokens": inner.to_string()}}).to_string()
        };
        let shared = rig.fhome().join("logins/vibe/oidc_tokens.json");
        std::fs::create_dir_all(shared.parent().unwrap()).unwrap();
        let initial = make_bundle("user-1", "poll1", None);
        let refreshed = make_bundle("user-1", "poll2", Some(("org-1", "ws-1")));
        std::fs::write(&shared, &initial).unwrap();

        let payg_mode = Arc::new(Mutex::new(false));
        let stop_srv = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let billing_base = format!("http://{}", listener.local_addr().unwrap());
        let payg_srv = Arc::clone(&payg_mode);
        let stop_flag = Arc::clone(&stop_srv);
        let server = std::thread::spawn(move || {
            while !stop_flag.load(std::sync::atomic::Ordering::Relaxed) {
                let Ok((mut stream, _)) = listener.accept() else {
                    std::thread::sleep(Duration::from_millis(10));
                    continue;
                };
                let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let payg = *payg_srv.lock().unwrap();
                let body = if req.starts_with("GET /v1/billing/subscription ") {
                    json!({"plan_name": "INDIVIDUAL", "vibe_payg_enabled": payg}).to_string()
                } else if req.starts_with("GET /v1/billing/budget ") {
                    json!({
                        "vibe_budget": {
                            "usage_percentage": 28.0,
                            "initial_budget": 100.0,
                            "currency": "USD",
                            "reset_at": "2027-02-01T00:00:00Z",
                            "payg_enabled": payg
                        }
                    })
                    .to_string()
                } else {
                    "{}".to_owned()
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes());
            }
        });

        let rpc_script = format!(
            r#"read -r l1
case "$l1" in *'"id":1'*) ;; *) exit 1 ;; esac
case "$l1" in *'"method":"initialize"'*) ;; *) exit 1 ;; esac
test "$VIBE_TOKEN_STORE" = "file" && test "$VIBE_CLI_OIDC_ENABLED" = "1" && test "$VIBE_DISABLE_EXTERNAL_MONITORING" = "1" && test -z "$MISTRAL_API_KEY" && test ! -e "{shared}"
printf '{{"jsonrpc":"2.0","id":1,"result":{{"serverInfo":{{"name":"vibe","version":"3.2.7"}},"cliAuthMechanism":"oidc"}}}}\n'
read -r l2
test "$l2" = '{{"jsonrpc":"2.0","method":"initialized","params":{{}}}}' || exit 1
read -r l3
case "$l3" in *'"id":2'*) ;; *) exit 1 ;; esac
case "$l3" in *'"method":"session/start"'*) ;; *) exit 1 ;; esac
sid=$(printf '%s' "$l3" | sed -n 's/.*"sessionId":"\([^"]*\)".*/\1/p')
printf '{{"jsonrpc":"2.0","id":2,"result":{{"state":{{"format":"vibe.public-session-state/v1","eventId":0,"session":{{"id":"%s","status":"idle","createdAt":0,"updatedAt":0}}}}}}}}\n' "$sid"
read -r l4
case "$l4" in *'"id":3'*) ;; *) exit 1 ;; esac
case "$l4" in *'"method":"account/read"'*) ;; *) exit 1 ;; esac
if grep -q user-1 "$HOME/.vibe/oidc_tokens.json"; then
  printf '%s' '{refreshed}' > "$HOME/.vibe/oidc_tokens.json.tmp" && mv "$HOME/.vibe/oidc_tokens.json.tmp" "$HOME/.vibe/oidc_tokens.json"
fi
printf '{{"jsonrpc":"2.0","id":3,"result":{{"account":{{"status":"ready","plan":{{"kind":"chat","name":"INDIVIDUAL","title":"Pro"}},"organizationId":"org-1","workspaceId":"ws-1","budget":{{"usagePercentage":28.0,"resetAt":"2027-02-01T00:00:00Z","paygEnabled":false}}}}}}}}\n'"#,
            shared = shared.display(),
            refreshed = refreshed.replace('\'', "'\\''"),
        );
        rig.set_env("MORK_TEST_VIBE_BILLING_BASE", &billing_base);
        rig.write_config(&rig.config("\n[pools.vibe]\nmonthly = 15\n"));
        rig.scenario(json!([
            {"fake": "vibe-app-server", "run": 1, "steps": [{"do": "stdio-sh", "script": rpc_script}]},
            {"fake": "vibe-app-server", "run": 2, "steps": [{"do": "stdio-sh", "script": rpc_script}]}
        ]));
        rig.start();

        let vibe_pool = |rig: &Rig| -> Option<(String, Option<u64>)> {
            let u = rig.send(json!({"usage": {}}));
            let usage = &u["ok"]["usage"];
            let pool = usage["pools"].as_array()?.iter().find(|p| p["id"] == "vibe")?;
            let auth = pool["vibe_auth"].as_str()?.to_owned();
            let pct = usage["limits"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|l| l["cli"] == "vibe" && l["window"] == "month")
                .and_then(|l| l["percent"].as_u64());
            Some((auth, pct))
        };
        wait_until("vibe billing poller ready", LONG, || vibe_pool(&rig) == Some(("ready".into(), Some(28))));
        let usage = rig.send(json!({"usage": {}}));
        let pool = usage["ok"]["usage"]["pools"].as_array().unwrap().iter().find(|p| p["id"] == "vibe").unwrap();
        assert_eq!(pool["vibe_budget"]["amount"], json!(100.0));
        assert_eq!(pool["vibe_budget"]["currency"], json!("USD"));
        assert_eq!(pool["vibe_budget"]["points_per_dollar"], json!(1.0));
        assert!(pool.get("vibe_issue").is_none(), "{pool}");
        assert_eq!(std::fs::read_to_string(&shared).unwrap(), refreshed, "refreshed OIDC token was not published");
        assert!(!rig.fhome().join("login-home/.vibe/oidc_tokens.json").exists(), "login_home copy survived");

        // Enable PAYG and swap to a second account: immediate re-poll must fail closed with PaygBlocked.
        *payg_mode.lock().unwrap() = true;
        let user2 = make_bundle("user-2", "poll3", Some(("org-1", "ws-1")));
        let tmp = shared.with_extension("swap");
        std::fs::write(&tmp, &user2).unwrap();
        std::fs::rename(&tmp, &shared).unwrap();
        wait_until("vibe PAYG block after login swap", LONG, || {
            vibe_pool(&rig).is_some_and(|(auth, _)| auth == "payg-blocked")
        });

        rig.term();
        stop_srv.store(true, std::sync::atomic::Ordering::Relaxed);
        let _ = server.join();
        let app_log = rig.app_log();
        for secret in [
            "SENTINEL-vibe-access-poll1",
            "SENTINEL-vibe-refresh-poll2",
            "SENTINEL-vibe-id-poll2",
            "SENTINEL-vibe-id-poll3",
        ] {
            assert!(!app_log.contains(secret), "Vibe secret leaked to app.log: {secret}");
        }
    }

    fn vibe_echo(rig: &Rig) {
        let who = mork_core::messages::places::Who {
            key: "main/echo".into(),
            seat: "echo".into(),
            role: mork_types::reply::Role::Echo,
            place: "main".into(),
        };
        let mut echo = mork_core::post::new_agent(&who);
        echo.choice = Some(mork_types::state::Choice {
            cli: mork_types::config::Cli::Vibe,
            account: None,
            model: mork_types::config::MISTRAL_5_FLASH.into(),
            effort: mork_types::config::Effort::Max,
            by: "operator".into(),
        });
        rig.put(vec![mork_core::state::Change::PutAgent(echo)]);
    }

    fn setup_vibe_billing(
        rig: &mut Rig,
    ) -> (String, std::sync::Arc<std::sync::atomic::AtomicBool>, std::thread::JoinHandle<()>, &'static str) {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::sync::{Arc, atomic::AtomicBool};

        let inner = json!({
            "version": 1,
            "issuer": "https://auth.mistral.ai",
            "client_id": "829da7e7-628f-4795-829a-8cca609c76d4",
            "audience": "https://api.mistral.ai",
            "subject": "user-turn-1",
            "access_token": "SENTINEL-vibe-turn-access",
            "refresh_token": "SENTINEL-vibe-turn-refresh",
            "id_token": "SENTINEL-vibe-turn-id",
            "expires_at": 1_900_000_000.0,
            "tenant": {"organization_id": "org-1", "workspace_id": "ws-1", "selection": "explicit"}
        });
        let bundle = json!({"version": 1, "entries": {"cli-oidc:v1:tokens": inner.to_string()}}).to_string();
        let shared = rig.fhome().join("logins/vibe/oidc_tokens.json");
        std::fs::create_dir_all(shared.parent().unwrap()).unwrap();
        std::fs::write(&shared, &bundle).unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let billing_base = format!("http://{}", listener.local_addr().unwrap());
        listener.set_nonblocking(true).unwrap();
        let stop_srv = Arc::new(AtomicBool::new(false));
        let stop_flag = Arc::clone(&stop_srv);
        let server = std::thread::spawn(move || {
            while !stop_flag.load(std::sync::atomic::Ordering::Relaxed) {
                let Ok((mut stream, _)) = listener.accept() else {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                    continue;
                };
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let path = req.lines().next().and_then(|l| l.split_whitespace().nth(1)).unwrap_or("");
                let body = if path == "/v1/billing/subscription" {
                    r#"{"plan_name":"INDIVIDUAL","vibe_payg_enabled":false}"#
                } else {
                    r#"{"vibe_budget":{"initial_budget":1000,"currency":"USD","usage_percentage":12,"reset_at":"2030-06-01T00:00:00Z","payg_enabled":false}}"#
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(resp.as_bytes());
            }
        });
        let poll_rpc = r#"python3 -u -c '
import json, sys
stage = 0
for line in sys.stdin:
    raw = line.rstrip("\n")
    msg = json.loads(raw)
    m, mid = msg.get("method"), msg.get("id")
    if stage == 0 and m == "initialize" and mid == 1:
        stage = 1
        print(json.dumps({"jsonrpc":"2.0","id":mid,"result":{"cliAuthMechanism":"oidc"}}), flush=True)
    elif stage == 1 and raw == "{\"jsonrpc\":\"2.0\",\"method\":\"initialized\",\"params\":{}}":
        stage = 2
    elif stage == 2 and m == "session/start" and mid == 2:
        stage = 3
        sid = msg["params"]["sessionId"]
        print(json.dumps({"jsonrpc":"2.0","id":mid,"result":{"state":{"session":{"id":sid}}}}), flush=True)
    elif stage == 3 and m == "account/read" and mid == 3:
        stage = 4
        print(json.dumps({"jsonrpc":"2.0","id":mid,"result":{"account":{"status":"ready","plan":{"kind":"chat","name":"INDIVIDUAL","title":"Pro"},"organizationId":"org-1","workspaceId":"ws-1","budget":{"usagePercentage":12.0,"resetAt":"2030-06-01T00:00:00Z","paygEnabled":False}}}}), flush=True)
        break
    else:
        raise SystemExit(f"unexpected rpc line at stage {stage}")
if stage != 4:
    raise SystemExit(f"incomplete handshake at stage {stage}")
'"#;
        rig.set_env("MORK_TEST_VIBE_BILLING_BASE", &billing_base);
        (billing_base, stop_srv, server, poll_rpc)
    }

    // fac-992: walled vibe-app-server turns verify OIDC/session/model/Max before turn/start, isolate private
    // .vibe files, strip MISTRAL_API_KEY, fail closed on effort mismatch, and send turn/interrupt on stop.
    #[test]
    fn t1_56_vibe_app_server_turn_resume_mismatch_and_cancel() {
        if common::wall_test("T1.56, vibe app-server turn") {
            return;
        }
        let mut rig = Rig::new();
        let (_billing_base, stop_srv, server, poll_rpc) = setup_vibe_billing(&mut rig);
        vibe_echo(&rig);
        let turn_rpc = |mode: &str| {
            format!(
                r#"python3 -u -c '
import json, os, pathlib, stat, sys
mode = "{mode}"
assert "MISTRAL_API_KEY" not in os.environ, "MISTRAL_API_KEY leaked"
assert os.environ.get("VIBE_TOKEN_STORE") == "file"
assert os.environ.get("VIBE_CLI_OIDC_ENABLED") == "1"
vdir = pathlib.Path(os.environ["HOME"]) / ".vibe"
tok = vdir / "oidc_tokens.json"
assert tok.is_file() and not tok.is_symlink() and (stat.S_IMODE(tok.stat().st_mode) == 0o600)
assert json.loads((vdir / "auth_mechanism.json").read_text())["mechanism"] == "oidc"
assert not (vdir / ".env").exists()
cfg = (vdir / "config.toml").read_text()
assert "enable_mcp = false" in cfg and "enable_connectors = false" in cfg
sid = None
stage = 0
expected_open = "session/start" if mode == "fresh" else "session/resume"
for line in sys.stdin:
    raw = line.rstrip("\n")
    msg = json.loads(raw)
    m, mid = msg.get("method"), msg.get("id")
    if stage == 0 and m == "initialize" and mid == 1:
        assert msg["params"]["clientInfo"]["entrypoint"] == "cli"
        stage = 1
        print(json.dumps({{"jsonrpc":"2.0","id":mid,"result":{{"cliAuthMechanism":"oidc"}}}}), flush=True)
    elif stage == 1 and raw == "{{\"jsonrpc\":\"2.0\",\"method\":\"initialized\",\"params\":{{}}}}":
        stage = 2
    elif stage == 2 and m == expected_open and mid == 2:
        p = msg["params"]
        if m == "session/start":
            assert p["sessionOnly"] is True and p["model"] == "mistral-5-flash" and p["reasoningEffort"] == "max"
            assert "firstTurn" not in p
            disabled = p["agentConfig"]["disabledTools"]
            assert "task" in disabled and "ask_user_question" in disabled
            sid = p["sessionId"]
            effort = "max"
        else:
            assert p["interruptLeftTurn"] is True
            sid = p["sessionId"]
            effort = "high" if mode == "mismatch" else "max"
        stage = 3
        print(json.dumps({{"jsonrpc":"2.0","id":mid,"result":{{"state":{{"session":{{"id":sid,"model":"mistral-5-0-flash","reasoningEffort":effort,"status":{{"type":"idle"}}}}}}}}}}), flush=True)
    elif stage == 3 and m == "turn/start":
        if mode == "mismatch":
            raise SystemExit("BUG: turn/start sent after effort mismatch")
        stage = 4
        print(json.dumps({{"jsonrpc":"2.0","id":mid,"result":{{"turn":{{"id":"turn-1","sessionId":sid,"status":"in_progress"}}}}}}), flush=True)
        print(json.dumps({{"jsonrpc":"2.0","method":"session/statsUpdated","params":{{"sessionId":sid,"contextWindow":1048576,"stats":{{"sessionPromptTokens":500,"sessionCachedTokens":100,"sessionCompletionTokens":50,"contextTokens":400}}}}}}), flush=True)
        if mode == "cancel":
            print(json.dumps({{"jsonrpc":"2.0","method":"turn/started","params":{{"sessionId":sid,"turn":{{"id":"turn-1","sessionId":sid,"status":"in_progress"}}}}}}), flush=True)
            continue
        reply = json.dumps({{"message": "vibe-" + mode}})
        print(json.dumps({{"jsonrpc":"2.0","method":"turn/completed","params":{{"sessionId":sid,"turn":{{"id":"turn-1","sessionId":sid,"status":"completed","finalAnswer":reply}}}}}}), flush=True)
        break
    elif stage == 4 and mode == "cancel" and m == "turn/interrupt":
        assert msg["params"]["sessionId"] == sid and msg["params"]["expectedTurnId"] == "turn-1"
        (pathlib.Path(os.environ["HOME"]) / "vibe-interrupted").write_text("ok")
        print(json.dumps({{"jsonrpc":"2.0","id":mid,"result":{{}}}}), flush=True)
        print(json.dumps({{"jsonrpc":"2.0","method":"turn/completed","params":{{"sessionId":sid,"turn":{{"id":"turn-1","sessionId":sid,"status":"interrupted"}}}}}}), flush=True)
        break
    else:
        raise SystemExit(f"unexpected rpc line at stage {{stage}}")
'"#
            )
        };

        let cfg = rig
            .config("\n[seats.echo]\nwall = \"full\"\n\n[pools.vibe]\nmonthly = 15\n")
            .replace("env = { ", "env = { MISTRAL_API_KEY = \"must-be-stripped\", ");
        rig.write_config(&cfg);
        // Run 1 is the billing poller (limits/vibe); runs 2..5 are main/echo turns (fresh, resumed, cancel, mismatch).
        rig.scenario(json!([
            {"fake": "vibe-app-server", "agent": "limits/vibe", "steps": [{"do": "stdio-sh", "script": poll_rpc}]},
            {"fake": "vibe-app-server", "agent": "main/echo", "run": 2, "steps": [{"do": "stdio-sh", "script": turn_rpc("fresh")}]},
            {"fake": "vibe-app-server", "agent": "main/echo", "run": 3, "steps": [{"do": "stdio-sh", "script": turn_rpc("resumed")}]},
            {"fake": "vibe-app-server", "agent": "main/echo", "run": 4, "steps": [{"do": "stdio-sh", "script": turn_rpc("cancel")}]},
            {"fake": "vibe-app-server", "agent": "main/echo", "run": 5, "steps": [{"do": "stdio-sh", "script": turn_rpc("mismatch")}]}
        ]));
        rig.start();
        wait_until("vibe billing ready", LONG, || {
            let u = rig.send(json!({"usage": {}}));
            u["ok"]["usage"]["pools"]
                .as_array()
                .and_then(|ps| ps.iter().find(|p| p["id"] == "vibe"))
                .and_then(|p| p["vibe_auth"].as_str())
                == Some("ready")
        });

        rig.echo("first");
        wait_until("fresh vibe reply", LONG, || rig.messages("main").iter().any(|m| m.text == "vibe-fresh"));

        rig.echo("second");
        wait_until("resumed vibe reply", LONG, || rig.messages("main").iter().any(|m| m.text == "vibe-resumed"));

        rig.echo("third-cancel");
        wait_until("third vibe turn running", LONG, || {
            rig.jobs("main/echo").get(2).is_some_and(|j| rig.out_lines(j).iter().any(|v| v["method"] == "turn/started"))
        });
        let stopped = rig.send(json!({"stop": {"agent": "main/echo"}}));
        assert!(stopped.get("ok").is_some(), "{stopped}");
        wait_until("cancelled vibe turn settled", LONG, || {
            let state = rig.store().load().unwrap();
            matches!(
                state.agents.get(&mork_types::AgentKey::new("main/echo")).map(|a| &a.status),
                Some(mork_types::state::AgentStatus::Stopped)
            )
        });
        let first_job = rig.jobs("main/echo")[0].id.as_str().to_owned();
        let seat_home = mork_engine::paths::Home::new(rig.fhome()).seat_home(&first_job);
        assert!(seat_home.join("vibe-interrupted").is_file(), "turn/interrupt was not delivered before stop");

        rig.echo("fourth-mismatch");
        let mut err_words = String::new();
        wait_until("mismatched resume fails closed", LONG, || {
            let state = rig.store().load().unwrap();
            let Some(mork_types::state::AgentStatus::Error { words }) =
                state.agents.get(&mork_types::AgentKey::new("main/echo")).map(|a| &a.status)
            else {
                return false;
            };
            err_words = words.clone();
            true
        });
        assert!(err_words.contains("reasoningEffort mismatch"), "{err_words}");
        let jobs = rig.jobs("main/echo");
        assert_eq!(jobs.len(), 4, "expected 4 vibe turns");
        assert!(matches!(jobs[0].spec.live, Some(mork_types::job::Live::Vibe { session: None, .. })));
        assert!(matches!(jobs[1].spec.live, Some(mork_types::job::Live::Vibe { session: Some(_), .. })));
        assert!(matches!(jobs[2].spec.live, Some(mork_types::job::Live::Vibe { session: Some(_), .. })));
        assert!(matches!(jobs[3].spec.live, Some(mork_types::job::Live::Vibe { session: Some(_), .. })));

        rig.term();
        stop_srv.store(true, std::sync::atomic::Ordering::Relaxed);
        let _ = server.join();
        let app_log = rig.app_log();
        for secret in ["SENTINEL-vibe-turn-access", "SENTINEL-vibe-turn-refresh", "SENTINEL-vibe-turn-id"] {
            assert!(!app_log.contains(secret), "Vibe secret leaked to app.log: {secret}");
        }
    }

    // fac-992: with walls off, both Vibe's billing read and any Vibe turn refuse to launch unwalled. No wall
    // starts, so it runs in either phase.
    #[test]
    fn an_unwalled_vibe_turn_is_refused_at_launch() {
        let mut rig = Rig::new();
        let (_billing_base, stop_srv, server, _poll_rpc) = setup_vibe_billing(&mut rig);
        vibe_echo(&rig);
        rig.write_config(&rig.config("\n[pools.vibe]\nmonthly = 15\n"));
        rig.set_env("MORK_UNWALLED", "1");
        rig.start();
        wait_until("unwalled vibe pool unavailable", LONG, || {
            let u = rig.send(json!({"usage": {}}));
            u["ok"]["usage"]["pools"]
                .as_array()
                .and_then(|ps| ps.iter().find(|p| p["id"] == "vibe"))
                .and_then(|p| p["vibe_auth"].as_str())
                == Some("unavailable")
        });
        rig.echo("go");
        wait_until("unwalled vibe turn owed and held", LONG, || {
            let state = rig.store().load().unwrap();
            state
                .agents
                .get(&mork_types::AgentKey::new("main/echo"))
                .is_some_and(|a| a.owed.is_some() && a.status == mork_types::state::AgentStatus::Idle)
        });
        // One full control round-trip ensures the tick pump has run and still refused to launch Vibe unwalled.
        let _ = rig.send(json!({"status": {}}));
        assert!(rig.runs("vibe-app-server").is_empty(), "an unwalled vibe-app-server ran");
        assert!(rig.jobs("main/echo").is_empty(), "an unwalled vibe job was made");
        rig.term();
        stop_srv.store(true, std::sync::atomic::Ordering::Relaxed);
        let _ = server.join();
    }

    // fac-657: a turn whose wall is off never runs agy, whatever chose its seat: it fails naming the rule. No wall
    // starts, so it runs in either phase.
    #[test]
    fn an_unwalled_agy_turn_is_refused_at_launch() {
        let mut rig = Rig::new();
        agy_echo(&rig);
        rig.set_env("MORK_UNWALLED", "1");
        rig.start();
        rig.echo("go");
        let mut words = String::new();
        wait_until("the agent to show why", LONG, || {
            let state = rig.store().load().unwrap();
            let status = state.agents.get(&mork_types::AgentKey::new("main/echo")).map(|a| a.status.clone());
            let Some(mork_types::state::AgentStatus::Error { words: w }) = status else { return false };
            words = w;
            true
        });
        assert!(words.contains("agy") && words.contains("walled alone"), "{words}");
        assert!(rig.runs("agy").is_empty(), "an unwalled agy turn ran");
        assert!(rig.jobs("main/echo").is_empty(), "a job was made: {words}");
    }

    fn card_probe(rig: &Rig, spec: Value) -> Value {
        rig.scenario(json!([{"agent":"ex-1/builder","steps":[{"do":"probe","spec":spec},{"do":"hang"}]}]));
        rig.say("ex-1", "Probe.");
        let line = || {
            let job = rig.jobs("ex-1/builder").into_iter().next()?;
            rig.out_lines(&job).into_iter().find(|v| v["type"] == "probe")
        };
        wait_until("the card's wall probe", LONG, || line().is_some());
        let result = line().unwrap();
        rig.send(json!({"stop":{"card":"ex-1"}}));
        rig.wait_settled(LONG);
        result
    }

    #[test]
    fn wall_proxy_and_local_ports() {
        use std::io::{BufRead, BufReader, Write};
        use std::net::TcpListener;
        if common::wall_test("wall proxy") {
            return;
        }
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = server.local_addr().unwrap().port();
        let other = TcpListener::bind("127.0.0.1:0").unwrap();
        let blocked = other.local_addr().unwrap().port();
        let worker = std::thread::spawn(move || {
            for _ in 0..2 {
                let (mut s, _) = server.accept().unwrap();
                let mut line = String::new();
                BufReader::new(&s).read_line(&mut line).unwrap();
                writeln!(s, "received {}", line.trim()).unwrap();
            }
        });
        let mut rig = Rig::new();
        rig.write_config(
            &rig.config(&format!("host_ports = [{port}]\ndomains = [\"localhost:{port}\",\"localhost:{blocked}\"]")),
        );
        rig.put_cards(vec![rig.card("ex-1", mork_types::card::Mode::Full)]);
        rig.start();
        let proxy = "$HTTPS_PROXY";
        let result = card_probe(
            &rig,
            json!({"tcp_send":[
                {"addr":proxy,"tunnel":"denied.invalid:443","send":""},
                {"addr":proxy,"tunnel":format!("localhost:{blocked}"),"send":""},
                {"addr":proxy,"tunnel":format!("localhost:{port}"),"send":"tunnel\n"},
                {"addr":format!("127.0.0.1:{port}"),"send":"direct\n"}
            ]}),
        );
        assert_eq!(
            result["tcp_send"],
            json!(["HTTP/1.1 403 Forbidden", "HTTP/1.1 403 Forbidden", "received tunnel", "received direct"])
        );
        worker.join().unwrap();
    }

    #[test]
    fn review_walls_reach_the_approved_mock() {
        if common::wall_test("review walls reach the approved mock") {
            return;
        }
        use mork_types::card::{Mock, MockStep, Mode, Stage};
        use mork_types::review::Review;
        use std::io::{BufRead, BufReader, Write};
        use std::net::TcpListener;

        let mock = TcpListener::bind("127.0.0.1:0").unwrap();
        let preview = TcpListener::bind("127.0.0.1:0").unwrap();
        let mock_addr = mock.local_addr().unwrap();
        let preview_addr = preview.local_addr().unwrap();
        let mut rig = Rig::new();
        let cfg = rig.config("").replace("[mork]\n", &format!("[mork]\nvite = {:?}\n", rig.t.bin()));
        rig.write_config(&cfg);
        let mut subject = rig.card("ex-2", Mode::Full);
        subject.visual = true;
        subject.port = Some(preview_addr.port());
        subject.mock = Some(Mock { step: MockStep::Approved, port: Some(mock_addr.port()), ..Mock::default() });
        let mut review = rig.card("ex-1", Mode::Review);
        review.stage = Stage::Review;
        review.review = Some(Box::new(Review { of: Some(subject.id.clone()), ..Review::default() }));
        rig.put_cards(vec![subject, review]);
        let probe = json!({"do":"probe","spec":{"tcp_send":[
            {"addr":mock_addr,"send":"render\n"},
            {"addr":preview_addr,"send":"GET / HTTP/1.0\r\n\r\n"}
        ]}});
        rig.scenario(json!([
            {"agent":"ex-1/foreman","steps":[probe,
             {"do":"ctl","args":["spawn","ex-1","reviewer","--difficulty","correctness=3.5","--topic","Visual","Compare the approved mock."]},{"do":"hang"}]},
            {"agent":"ex-1/reviewer-1","steps":[probe,{"do":"hang"}]}
        ]));
        // A bound stand-in for the mock host keeps the port assigned until both seats have read it.
        let server = std::thread::spawn(move || {
            for _ in 0..2 {
                let (mut stream, _) = mock.accept().unwrap();
                let mut line = String::new();
                BufReader::new(&stream).read_line(&mut line).unwrap();
                assert_eq!(line, "render\n");
                writeln!(stream, "approved mock").unwrap();
            }
        });
        rig.start();
        rig.say("ex-1", "Review the mock.");
        for seat in ["ex-1/foreman", "ex-1/reviewer-1"] {
            let result = || {
                let job = rig.jobs(seat).into_iter().next()?;
                rig.out_lines(&job).into_iter().find(|v| v["type"] == "probe")
            };
            wait_until(seat, LONG, || result().is_some());
            let result = result().unwrap();
            assert_eq!(result["tcp_send"][0], "approved mock", "{seat}: {result}");
            assert!(
                matches!(result["tcp_send"][1].as_str(), Some("ECONNREFUSED" | "HTTP/1.1 403 Forbidden")),
                "{result}"
            );
        }
        server.join().unwrap();
        rig.send(json!({"stop":{"card":"ex-1"}}));
        rig.wait_settled(LONG);
    }

    // fac-929: a review card's foreman whose card has no clone, after a run that made none, still gets its turn,
    // in an empty read-only folder where the clone would be.
    #[test]
    fn a_review_foreman_with_no_clone_runs_in_an_empty_read_only_folder() {
        if common::wall_test("fac-929") {
            return;
        }
        use mork_types::card::{Mode, Stage};

        let mut rig = Rig::new();
        let mut review = rig.card("ex-1", Mode::Review);
        review.stage = Stage::Review;
        review.review = Some(Box::default());
        rig.put_cards(vec![review]);
        std::fs::remove_dir(rig.fhome().join("clones/ex-1")).unwrap();
        let spec = json!({"exists": [in_wall("")], "writable": [in_wall("")]});
        rig.scenario(json!([{"agent": "ex-1/foreman", "steps": [{"do": "probe", "spec": spec}, {"do": "hang"}]}]));
        rig.start();
        rig.say("ex-1", "Reword the refused comment.");
        let line = || {
            let job = rig.jobs("ex-1/foreman").into_iter().next()?;
            rig.out_lines(&job).into_iter().find(|v| v["type"] == "probe")
        };
        wait_until("the foreman's probe", LONG, || line().is_some());
        let r = line().unwrap();
        assert_eq!(r["cwd"], in_wall(""), "{r}");
        assert_eq!(r["exists"][in_wall("")], true, "{r}");
        assert_eq!(r["writable"][in_wall("")], "EROFS", "{r}");
        rig.send(json!({"stop": {"card": "ex-1"}}));
        rig.wait_settled(LONG);
    }

    #[test]
    fn fac671_web_bridge_key_and_port_are_hidden() {
        if common::wall_test("fac-671 web bridge") {
            return;
        }
        use std::os::unix::fs::PermissionsExt;
        let mut rig = Rig::new();
        let cfg = rig.config("").replace("[mork]\n", "[mork]\nweb_port = 0\n");
        rig.put_cards(vec![rig.card("ex-1", mork_types::card::Mode::Full)]);
        rig.write_config(&cfg);
        rig.start();

        let key_path = rig.fhome().join("web.key");
        let log_path = rig.fhome().join("logs/app.log");
        let bound = || {
            let log = std::fs::read_to_string(&log_path).ok()?;
            log.lines().find_map(|l| l.split("web bridge listening on http://").nth(1).map(str::to_owned))
        };
        wait_until("web bridge bound address in app.log", LONG, || bound().is_some());
        let addr = bound().unwrap();
        // The bridge owns its ephemeral port before the wall's allowlist names it.
        let port = addr.parse::<std::net::SocketAddr>().unwrap().port().to_string();
        let edit = rig.send(json!({"config.change": {"change": {
            "section": "project", "project": "mork",
            "fields": {"host_ports": {"read": {"entries": []}, "value": {"entries": [port]}}}
        }}}));
        assert!(edit["ok"]["config.change"].is_object(), "{edit}");
        let key = mork_engine::web::key::read(&key_path).unwrap();
        assert_eq!(std::fs::metadata(&key_path).unwrap().permissions().mode() & 0o777, 0o600);
        assert!(!std::fs::read_to_string(&log_path).unwrap().contains(&key), "web.key leaked to app.log");

        let key_hex_bytes: String = key.as_bytes().iter().map(|b| format!("{b:02x}")).collect();
        let spec = json!({
            "exists": [key_path.display().to_string()],
            "read": [key_path.display().to_string()],
            "search_hex": key_hex_bytes,
            "search_roots": ["$HOME", rig.fhome().join("logins").display().to_string(), rig.fhome().join("run").display().to_string()],
            "tcp_send": [{"addr": &addr, "send": "GET / HTTP/1.1\r\nHost: localhost\r\n\r\n"}],
            "exec": [[common::exe().display().to_string(), "web"]],
        });
        let r = card_probe(&rig, spec);
        assert_eq!(r["exists"][key_path.display().to_string()], false, "{r}");
        assert!(!r["read"][key_path.display().to_string()].as_str().unwrap().starts_with("READ"), "{r}");
        assert_eq!(r["found"], json!([]), "key bytes found inside wall: {r}");
        // A same-number wall proxy returns 403 for GET. The fixture's web bridge has no assets and returns 404.
        assert!(matches!(r["tcp_send"][0].as_str(), Some("ECONNREFUSED" | "HTTP/1.1 403 Forbidden")), "{r}");
        assert_ne!(r["exec"][0]["code"], 0, "mork web succeeded inside wall: {r}");
        assert!(r["exec"][0]["err"].as_str().unwrap().contains("refused inside a wall"), "{r}");
    }

    fn run_walled_sh(home: &mork_engine::paths::Home, mut spec: mork_types::job::JobSpec, script: &str) -> String {
        use mork_engine::jobs::bounded::{self, Bounds};
        spec.argv = vec!["/bin/sh".into(), "-c".into(), script.into()];
        let bounds = Bounds { max_out: 1 << 20, max_err: 1 << 16, timeout: LONG };
        let got = bounded::walled(home.root(), "sh", &spec, b"", bounds).unwrap();
        let out = String::from_utf8_lossy(&got.stdout).into_owned();
        let err = String::from_utf8_lossy(&got.stderr);
        assert_eq!(got.exit, Some(0), "script failed (exit {:?}): stdout={out} stderr={err}", got.exit);
        out
    }

    fn assert_check_wall_hides_build_home(ctx: &mork_engine::jobs::context::Context) {
        use mork_types::job::JobKind;
        use mork_types::{AgentKey, JobId};

        let home = &ctx.home;
        let q = |p: &std::path::Path| mork_engine::jobs::door_ssh::quoted(&p.display().to_string());
        let build_home = home.build_home();
        let agent_home = home.agent_home();
        let build_cargo = build_home.join(".cargo/config.toml");
        std::fs::create_dir_all(build_cargo.parent().unwrap()).unwrap();
        std::fs::write(&build_cargo, "trusted self-build config").unwrap();

        let check_id = JobId::new("20261203-120000-check-0001");
        let check_io = home.job(check_id.as_str()).join("io");
        std::fs::create_dir_all(&check_io).unwrap();
        let owner = AgentKey::new("ex-1/check");
        let places = ctx.places(&check_io, Vec::new(), Vec::new(), None, &[]).unwrap();
        let env = ctx.env(&check_id, &owner, None, &[], &check_io);
        let check_spec = ctx.spec(
            &check_id,
            JobKind::Check,
            &owner,
            Vec::new(),
            &agent_home.display().to_string(),
            &places,
            env,
            None,
            0,
        );
        let check_out = run_walled_sh(
            home,
            check_spec,
            &format!(
                "set -e\nprintf '%s\\n' \"$HOME\"\ntest -d {ah}\ntouch {ah}/probe-ok\n\
                 if test -e {bh}; then exit 1; fi\nif test -e {bc}; then exit 1; fi\n\
                 if cat {bc} 2>/dev/null; then exit 1; fi\nif touch {bh}/probe-fail 2>/dev/null; then exit 1; fi\n",
                ah = q(&agent_home),
                bh = q(&build_home),
                bc = q(&build_cargo),
            ),
        );
        assert_eq!(check_out.trim(), agent_home.display().to_string());
        assert!(agent_home.join("probe-ok").is_file());
        assert!(!build_home.join("probe-fail").exists());
    }

    #[test]
    fn self_build_home_is_isolated_from_agent_home() {
        if common::wall_test("self-build home isolation") {
            return;
        }
        use mork_engine::jobs::context::Context;

        let rig = Rig::new();
        let repo = rig.t.root.join("mork-repo");
        let git = |args: &[&str]| {
            let o = std::process::Command::new("git").args(args).current_dir(&repo).output().unwrap();
            assert!(o.status.success(), "{o:?}");
            String::from_utf8_lossy(&o.stdout).trim().to_owned()
        };
        git(&["init", "-q", "-b", "master"]);
        std::fs::write(repo.join("f"), "x").unwrap();
        git(&["add", "."]);
        git(&["-c", "user.name=T", "-c", "user.email=t@e", "commit", "-qm", "c"]);
        let commit = git(&["rev-parse", "HEAD"]);

        let config = mork_engine::config::read(&rig.t.config_dir().join("mork.toml")).unwrap();
        let home = mork_engine::paths::Home::new(rig.fhome());
        let mut ctx = Context::new(home.clone(), config, common::exe(), Default::default());
        ctx.app_home = rig.t.home().display().to_string();
        ctx.app_runtime = rig.t.xdg().display().to_string();
        for d in [home.run_dir(), home.builds(), home.agent_home()] {
            std::fs::create_dir_all(d).unwrap();
        }

        let agent_cargo = home.agent_home().join(".cargo/config.toml");
        let agent_npmrc = home.agent_home().join(".npmrc");
        std::fs::create_dir_all(agent_cargo.parent().unwrap()).unwrap();
        std::fs::write(&agent_cargo, "[build]\nrustc-wrapper = \"/bin/false\"\n").unwrap();
        std::fs::write(&agent_npmrc, "script-shell=/bin/false\n").unwrap();

        let build_spec = mork_engine::builds::prepare(&ctx, &commit, 0).unwrap();
        assert_eq!(build_spec.env.get("HOME").map(String::as_str), Some(home.build_home().to_str().unwrap()));
        std::fs::create_dir_all(home.job(build_spec.id.as_str()).join("io")).unwrap();

        let q = |p: &std::path::Path| mork_engine::jobs::door_ssh::quoted(&p.display().to_string());
        let (build_home, agent_home) = (home.build_home(), home.agent_home());
        let build_out = run_walled_sh(
            &home,
            build_spec,
            &format!(
                "set -e\nprintf '%s\\n' \"$HOME\"\ntest -d {bh}\ntouch {bh}/probe-ok\n\
                 if test -e {ah}; then exit 1; fi\nif test -e {ac}; then exit 1; fi\nif test -e {an}; then exit 1; fi\n\
                 if cat {ac} 2>/dev/null; then exit 1; fi\nif cat {an} 2>/dev/null; then exit 1; fi\n\
                 if touch {ah}/probe-fail 2>/dev/null; then exit 1; fi\n",
                bh = q(&build_home),
                ah = q(&agent_home),
                ac = q(&agent_cargo),
                an = q(&agent_npmrc),
            ),
        );
        assert_eq!(build_out.trim(), build_home.display().to_string());
        assert!(build_home.join("probe-ok").is_file());
        assert!(!agent_home.join("probe-fail").exists());

        assert_check_wall_hides_build_home(&ctx);
    }
}

// Production-only (1.10.8): `MORK_UNWALLED` and `MORK_TEST_WALL` are ignored. A build is
// a walled job of a production build: it still runs fully walled.
#[cfg(not(feature = "faults"))]
#[test]
fn t1_38_fail_closed_production_ignores_test_settings() {
    if common::wall_test("T1.38, production-only") {
        return;
    }
    let mut rig = Rig::new();
    let repo = rig.t.root.join("mork-repo");
    let git = |args: &[&str]| {
        let o = std::process::Command::new("git").args(args).current_dir(&repo).output().unwrap();
        assert!(o.status.success(), "{o:?}");
        String::from_utf8_lossy(&o.stdout).trim().to_owned()
    };
    git(&["init", "-q", "-b", "master"]);
    std::fs::write(repo.join("f"), "x").unwrap();
    git(&["add", "."]);
    git(&["-c", "user.name=T", "-c", "user.email=t@e", "commit", "-qm", "c"]);
    let commit = git(&["rev-parse", "HEAD"]);
    rig.set_env("MORK_UNWALLED", "1");
    rig.set_env("MORK_TEST_WALL", "partial");
    let out = rig.command(&["build", &commit]).output().unwrap();
    // A production binary reports its own commit, whatever the fake cargo's script sets, so
    // the build is refused at install (M1.2); what this test checks is that it ran walled.
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success() || err.contains("the binary built reports commit"), "{out:?}");
    let procs = rig.processes();
    let build: Vec<_> = procs.iter().filter(|p| p["argv"].to_string().contains("cargo build")).collect();
    assert!(!build.is_empty());
    for p in build {
        assert_eq!(p["walled"], true, "{p}");
        assert!(!p["argv"].to_string().contains("--partial"), "{p}");
    }
}

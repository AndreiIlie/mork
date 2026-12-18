// The npm ci snapshots in the wall (fac-986): a real offline npm project filled once in a staging job that sees no
// clone, then copied into each card's clone.

// why: test code: a failed unwrap is the test failing, which 1.12.4 leaves to tests.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, dead_code)]

mod common;

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use common::builds::git;
use common::{Rig, wait_until};
use mork_core::state::Change;
use mork_types::card::{Mode, Stage};
use mork_types::landing::{Candidate, Landing};
use mork_types::state::{Job, Settlement};
use mork_types::work::Purpose;
use serde_json::{Value, json};

const LONG: Duration = Duration::from_secs(180);
const NPM_CI: &str = "npm ci --offline --no-audit --no-fund";

// The folder holding `bin/node`, for the rig's project to list as a toolchain when the system's has none.
fn node_home() -> Option<PathBuf> {
    let path = std::env::var("PATH").unwrap_or_default();
    let node = path.split(':').map(|d| Path::new(d).join("node")).find(|p| p.is_file()).expect("no node on PATH");
    let bin = node.canonicalize().unwrap().parent().unwrap().to_owned();
    (!bin.starts_with("/usr") && !bin.starts_with("/bin")).then(|| bin.parent().unwrap().to_owned())
}

fn npm(rig: &Rig, dir: &Path, args: &[&str]) {
    let home = rig.t.root.join("npm-home");
    std::fs::create_dir_all(&home).unwrap();
    let out = std::process::Command::new("npm").args(args).current_dir(dir).env("HOME", &home).output().unwrap();
    assert!(out.status.success(), "npm {args:?}: {}", String::from_utf8_lossy(&out.stderr));
}

// A project as the first consumer's: a dependency with a `.bin` link, a `prepare` script that sets the Git hooks
// path where there is a `.git`, and a lockfile. `extra` is a dependency the lockfile lacks, which fails `npm ci`.
fn project(rig: &Rig, extra: bool) -> String {
    let repo = rig.t.root.join("mork-repo");
    let dep = rig.t.root.join("dep-src/package");
    std::fs::create_dir_all(&dep).unwrap();
    std::fs::write(dep.join("package.json"), r#"{"name":"dep","version":"1.0.0","bin":{"dep":"cli.js"}}"#).unwrap();
    std::fs::write(dep.join("cli.js"), "#!/usr/bin/env node\nconsole.log('dep');\n").unwrap();
    std::fs::write(dep.join("index.js"), "module.exports = 'dep';\n").unwrap();
    std::fs::create_dir_all(repo.join("vendor")).unwrap();
    std::fs::create_dir_all(repo.join("scripts")).unwrap();
    let tar = std::process::Command::new("tar")
        .args(["czf", repo.join("vendor/dep-1.0.0.tgz").to_str().unwrap(), "package"])
        .current_dir(dep.parent().unwrap())
        .status()
        .unwrap();
    assert!(tar.success());
    let prepare = "const fs = require('fs');\nif (!fs.existsSync('.git')) process.exit(0);\n\
                   require('child_process').execFileSync('git', ['config', 'core.hooksPath', 'hooks']);\n";
    std::fs::write(repo.join("scripts/prepare.cjs"), prepare).unwrap();
    std::fs::write(repo.join(".gitignore"), "node_modules\n").unwrap();
    let package = |deps: &str| {
        format!(
            r#"{{"name":"app","version":"1.0.0","scripts":{{"prepare":"node scripts/prepare.cjs"}},"dependencies":{{{deps}}}}}"#
        )
    };
    let dep = r#""dep":"file:vendor/dep-1.0.0.tgz""#;
    std::fs::write(repo.join("package.json"), package(dep)).unwrap();
    git(&repo, &["init", "-q", "-b", "master"]);
    git(&repo, &["config", "user.email", "t@example.invalid"]);
    git(&repo, &["config", "user.name", "T"]);
    npm(rig, &repo, &["install", "--package-lock-only", "--offline", "--no-audit", "--no-fund", "--ignore-scripts"]);
    if extra {
        std::fs::write(repo.join("package.json"), package(&format!(r#"{dep},"missing":"1.0.0""#))).unwrap();
    }
    commit(&repo, "the project")
}

fn commit(repo: &Path, message: &str) -> String {
    git(repo, &["add", "."]);
    git(repo, &["commit", "-q", "-m", message]);
    git(repo, &["rev-parse", "HEAD"])
}

fn configure_with(rig: &Rig, command: &str, extra_project: &str, extra_toolchains: &[PathBuf]) {
    let mut toolchains = Vec::new();
    for dir in extra_toolchains {
        toolchains.push(format!("{{ path = {:?}, bin = \"bin\" }}", dir.display().to_string()));
    }
    if let Some(home) = node_home() {
        toolchains.push(format!("{{ path = {:?}, bin = \"bin\" }}", home.display().to_string()));
    }
    let toolchain =
        if toolchains.is_empty() { String::new() } else { format!("toolchains = [{}]\n", toolchains.join(", ")) };
    let install = format!("{NPM_CI} && touch .git/fallback-ran");
    let after = "node scripts/prepare.cjs && touch .git/after-ran";
    rig.write_config(&rig.config(&format!(
        "install = {install:?}\n{toolchain}{extra_project}[projects.mork.npm_ci]\ncommand = {command:?}\n\
         inputs = [\"vendor/dep-1.0.0.tgz\", \"scripts/prepare.cjs\"]\nafter = {after:?}\n"
    )));
}

fn configure(rig: &Rig, command: &str) {
    configure_with(rig, command, "", &[]);
}

// A clean git checks repo with one executable script that writes an empty findings report to `--json <path>`.
fn checks_repo(rig: &Rig) -> (PathBuf, String) {
    let dir = rig.t.root.join("checks-repo");
    std::fs::create_dir_all(&dir).unwrap();
    let script = dir.join("check.sh");
    std::fs::write(&script, "#!/bin/sh\necho '{\"findings\":[]}' > \"$4\"\n").unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    git(&dir, &["init", "-q", "-b", "master"]);
    git(&dir, &["config", "user.email", "t@example.invalid"]);
    git(&dir, &["config", "user.name", "T"]);
    commit(&dir, "checks");
    let cfg = format!(
        "[projects.mork.checks]\nfolder = {:?}\ncommand = {:?}\n",
        dir.display().to_string(),
        script.display().to_string()
    );
    (dir, cfg)
}

fn train_card(rig: &Rig, id: &str, on: &str, commit: &str) -> mork_types::card::Card {
    let mut card = rig.card(id, Mode::Full);
    card.stage = Stage::Merging;
    card.head = Some(mork_types::Sha::new(commit));
    card.base_tip = Some(mork_types::Sha::new(on));
    let k: Candidate =
        serde_json::from_value(json!({"at": 1, "on": on, "clone": 1, "commit": commit, "tree": null})).unwrap();
    card.landing = Some(Landing::Test(k));
    card
}

fn train_checkout(rig: &Rig, repo: &Path, id: &str, at: &str) -> PathBuf {
    let dir = rig.fhome().join("trains").join(format!("{id}-1"));
    std::fs::create_dir_all(dir.parent().unwrap()).unwrap();
    git(dir.parent().unwrap(), &["clone", "-q", repo.to_str().unwrap(), dir.to_str().unwrap()]);
    git(&dir, &["checkout", "-q", at]);
    dir
}

// A card about to be cloned at `at`, as a start leaves it.
fn starting(rig: &Rig, id: &str, at: &str) -> (mork_types::card::Card, Change) {
    let mut card = rig.card(id, Mode::Light);
    card.stage = Stage::Starting;
    card.base_tip = Some(mork_types::Sha::new(at));
    let clone = Purpose::Clone { card: card.id.clone(), at: mork_types::Sha::new(at), branch: id.to_owned() };
    (card, Change::PutOwedWork(clone))
}

fn output(rig: &Rig, job: &Job) -> String {
    std::fs::read_to_string(rig.job_dir(job).join("out.jsonl")).unwrap_or_default()
}

fn settled(rig: &Rig, owner: &str, n: usize) -> Vec<Job> {
    wait_until(&format!("{n} settled jobs of {owner}"), LONG, || {
        rig.jobs(owner).iter().filter(|j| j.settled.is_some()).count() >= n
    });
    rig.jobs(owner)
}

fn fills_now(rig: &Rig) -> Vec<(PathBuf, String)> {
    let Ok(read) = std::fs::read_dir(rig.fhome().join("jobs")) else { return Vec::new() };
    let mut dirs: Vec<PathBuf> = read
        .map(|e| e.unwrap().path())
        .filter(|p| p.file_name().unwrap().to_str().unwrap().contains("-mork-snapshot-"))
        .collect();
    dirs.sort();
    dirs.into_iter().map(|d| (d.clone(), std::fs::read_to_string(d.join("out.jsonl")).unwrap_or_default())).collect()
}

// The fills' job folders, oldest first, once `n` of them ended: a fill is no card's job, so the state loaded for a
// test no longer lists one that settled.
fn fills(rig: &Rig, n: usize) -> Vec<(PathBuf, String)> {
    let ended = |fills: &Vec<(PathBuf, String)>| fills.iter().filter(|(_, out)| out.contains("published")).count();
    wait_until(&format!("{n} ended fills"), LONG, || ended(&fills_now(rig)) >= n);
    fills_now(rig)
}

fn restored(rig: &Rig, clone: &Path, owner: &str) {
    let job = settled(rig, owner, 1).remove(0);
    assert_eq!(job.settled, Some(Settlement::Applied), "{owner}: {}", output(rig, &job));
    assert!(output(rig, &job).contains(": restored"), "{owner}: {}", output(rig, &job));
    assert_eq!(std::fs::read_to_string(clone.join("node_modules/dep/index.js")).unwrap(), "module.exports = 'dep';\n");
    let link = clone.join("node_modules/.bin/dep");
    assert_eq!(std::fs::read_link(&link).unwrap(), Path::new("../dep/cli.js"));
    assert!(clone.join("node_modules/.package-lock.json").is_file());
    assert_eq!(git(clone, &["config", "core.hooksPath"]), "hooks", "{owner}");
    assert!(clone.join(".git/after-ran").exists() && !clone.join(".git/fallback-ran").exists(), "{owner}");
}

#[test]
fn one_fill_serves_card_clones_until_an_input_changes() {
    if common::wall_test("npm ci snapshots") {
        return;
    }
    let mut rig = Rig::new();
    let first = project(&rig, false);
    let repo = rig.t.root.join("mork-repo");
    std::fs::write(
        repo.join("scripts/prepare.cjs"),
        std::fs::read_to_string(repo.join("scripts/prepare.cjs")).unwrap() + "// changed\n",
    )
    .unwrap();
    let second = commit(&repo, "another hook helper");
    git(&rig.fhome(), &["clone", "-q", "--bare", repo.to_str().unwrap(), "mirrors/mork"]);
    let clones = rig.fhome().join("clones");
    let entries = rig.fhome().join("snapshots/mork/entries");
    let sibling = clones.join("ex-9");
    std::fs::create_dir_all(&sibling).unwrap();
    std::fs::write(sibling.join("secret.txt"), "a sibling clone's file").unwrap();
    // The fill reports what it reaches: its own folders alone are writable, and no card's clone is there.
    let spec = json!({"read": [sibling.join("secret.txt")], "exists": [clones.join("ex-1"), sibling],
                      "writable": ["$HOME", ".", rig.fhome().join("snapshots/mork"), entries, rig.agent_home()]});
    let probe = mork_engine::jobs::door_ssh::quoted(&spec.to_string());
    configure(&rig, &format!("{NPM_CI} && probe {probe}"));
    let ((one, clone_one), (two, clone_two)) = (starting(&rig, "ex-1", &first), starting(&rig, "ex-2", &first));
    rig.put_cards(vec![one, two]);
    rig.put(vec![clone_one, clone_two]);
    rig.start();

    restored(&rig, &clones.join("ex-1"), "ex-1/install");
    restored(&rig, &clones.join("ex-2"), "ex-2/install");

    let fills_now = fills(&rig, 1);
    assert_eq!(fills_now.len(), 1, "npm ci ran once for two overlapping checkouts");
    let (fill, out) = &fills_now[0];
    let staging = rig.fhome().join("snapshots/mork/staging");
    let spec: Value = serde_json::from_str(&std::fs::read_to_string(fill.join("job.json")).unwrap()).unwrap();
    assert!(spec["env"]["HOME"].as_str().unwrap().starts_with(staging.to_str().unwrap()), "{spec}");
    let lines = out.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok());
    let seen = lines.into_iter().find(|v| v["type"] == "probe").expect("the fill's probe");
    assert_eq!((&seen["writable"]["$HOME"], &seen["writable"]["."]), (&json!("WROTE"), &json!("WROTE")), "{seen}");
    for shut in [rig.fhome().join("snapshots/mork"), entries.clone(), rig.agent_home()] {
        assert_ne!(seen["writable"][shut.to_str().unwrap()], "WROTE", "{seen}");
    }
    assert!(seen["exists"].as_object().unwrap().values().all(|v| v == false), "{seen}");
    assert!(
        !seen["read"][sibling.join("secret.txt").to_str().unwrap()].as_str().unwrap().starts_with("READ"),
        "{seen}"
    );
    assert!(out.contains(": published"), "{out}");
    assert_eq!(std::fs::read_dir(&staging).unwrap().count(), 0);

    // A checkout's writes, through its links too, stay its own.
    let entry = std::fs::read_dir(&entries).unwrap().next().unwrap().unwrap().path();
    std::fs::write(clones.join("ex-1/node_modules/.bin/dep"), "changed in ex-1").unwrap();
    for other in [entry.clone(), clones.join("ex-2")] {
        let cli = std::fs::read_to_string(other.join("node_modules/dep/cli.js")).unwrap();
        assert!(cli.starts_with("#!/usr/bin/env node"), "{}: {cli}", other.display());
    }

    // After a restart the entry still serves its key with no fill, including train checks & suite runs on a dirty
    // node_modules (even with a 0o555 folder), then lockfile, inputs, command and node-path changes each fill anew.
    rig.term();
    let (_, checks_cfg) = checks_repo(&rig);
    let train_dir = train_checkout(&rig, &repo, "ex-t1", &first);
    std::fs::create_dir_all(train_dir.join("node_modules/readonly/sub")).unwrap();
    std::fs::write(train_dir.join("node_modules/dirty-junk"), "stale").unwrap();
    std::fs::set_permissions(train_dir.join("node_modules/readonly"), std::fs::Permissions::from_mode(0o555)).unwrap();
    let pkg = std::fs::read_to_string(repo.join("package.json")).unwrap().replacen(
        r#""version":"1.0.0""#,
        r#""version":"1.0.1""#,
        1,
    );
    std::fs::write(repo.join("package.json"), pkg).unwrap();
    npm(&rig, &repo, &["install", "--package-lock-only", "--offline", "--no-audit", "--no-fund", "--ignore-scripts"]);
    let lock_changed = commit(&repo, "lockfile bump");
    git(&rig.fhome().join("mirrors/mork"), &["fetch", "-q", repo.to_str().unwrap(), "master:master"]);
    configure_with(&rig, &format!("{NPM_CI} && probe {probe}"), &checks_cfg, &[]);
    let ((three, clone_three), (four, clone_four), (five, clone_five)) =
        (starting(&rig, "ex-3", &first), starting(&rig, "ex-4", &second), starting(&rig, "ex-5", &lock_changed));
    let tr_card = train_card(&rig, "ex-t1", &first, &first);
    let tr_checks = Purpose::TrainRun {
        card: tr_card.id.clone(),
        commit: mork_types::Sha::new(&first),
        on: mork_types::Sha::new(&first),
        clone: 1,
        checks: true,
        test: None,
        unwalled: false,
        cargo_target: None,
    };
    rig.put_cards(vec![three, four, five, tr_card]);
    rig.put(vec![clone_three, clone_four, clone_five, Change::PutOwedWork(tr_checks)]);
    rig.start();

    restored(&rig, &clones.join("ex-3"), "ex-3/install");
    let tr_job = settled(&rig, "ex-t1/train", 1).remove(0);
    assert_eq!(tr_job.settled, Some(Settlement::Applied), "{}", output(&rig, &tr_job));
    assert!(output(&rig, &tr_job).contains(": restored"), "{}", output(&rig, &tr_job));
    assert!(!train_dir.join("node_modules/dirty-junk").exists());
    assert!(!train_dir.join("node_modules/readonly").exists());
    assert_eq!(git(&train_dir, &["config", "core.hooksPath"]), "hooks");
    assert!(train_dir.join(".git/after-ran").exists() && !train_dir.join(".git/fallback-ran").exists());
    restored(&rig, &clones.join("ex-4"), "ex-4/install");
    restored(&rig, &clones.join("ex-5"), "ex-5/install");
    assert_eq!(fills(&rig, 3).len(), 3, "only inputs and lockfile changes filled");

    // Train suite run reuses the same key with dirty node_modules replaced again and zero new fills.
    rig.term();
    std::fs::write(train_dir.join("node_modules/from-checks"), "junk").unwrap();
    let tr_suite = Purpose::TrainRun {
        card: "ex-t1".into(),
        commit: mork_types::Sha::new(&first),
        on: mork_types::Sha::new(&first),
        clone: 1,
        checks: false,
        test: Some("test -f node_modules/dep/index.js && ! test -e node_modules/from-checks".into()),
        unwalled: false,
        cargo_target: None,
    };
    rig.put(vec![Change::PutOwedWork(tr_suite)]);
    rig.start();
    let suite_jobs = settled(&rig, "ex-t1/train", 2);
    let suite_job = suite_jobs.last().unwrap();
    assert_eq!(suite_job.settled, Some(Settlement::Applied), "{}", output(&rig, suite_job));
    assert!(output(&rig, suite_job).contains(": restored"), "{}", output(&rig, suite_job));
    let final_json: Value =
        serde_json::from_str(&std::fs::read_to_string(rig.job_dir(suite_job).join("io/final.json")).unwrap()).unwrap();
    assert_eq!((&final_json["ran"], &final_json["exit"]), (&json!(true), &json!(0)), "{final_json}");
    assert_eq!(fills(&rig, 3).len(), 3, "train suite reused the snapshot without another fill");

    // Changing `command` produces a new key and a 4th fill.
    rig.term();
    configure_with(&rig, &format!("{NPM_CI} --prefer-offline"), "", &[]);
    let (six, clone_six) = starting(&rig, "ex-6", &first);
    rig.put_cards(vec![six]);
    rig.put(vec![clone_six]);
    rig.start();
    restored(&rig, &clones.join("ex-6"), "ex-6/install");
    assert_eq!(fills(&rig, 4).len(), 4, "changed command filled anew");

    // Changing the resolved node path on PATH produces a new key and a 5th fill.
    rig.term();
    let real_node = std::env::var("PATH")
        .unwrap_or_default()
        .split(':')
        .map(|d| Path::new(d).join("node"))
        .find(|p| p.is_file())
        .unwrap()
        .canonicalize()
        .unwrap();
    let alt_node_root = rig.t.root.join("alt-node");
    std::fs::create_dir_all(alt_node_root.join("bin")).unwrap();
    let wrapper = alt_node_root.join("bin/node");
    std::fs::write(&wrapper, format!("#!/bin/sh\nexec {} \"$@\"\n", real_node.display())).unwrap();
    std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755)).unwrap();
    configure_with(&rig, &format!("{NPM_CI} --prefer-offline"), "", &[alt_node_root]);
    let (seven, clone_seven) = starting(&rig, "ex-7", &first);
    rig.put_cards(vec![seven]);
    rig.put(vec![clone_seven]);
    rig.start();
    restored(&rig, &clones.join("ex-7"), "ex-7/install");
    assert_eq!(fills(&rig, 5).len(), 5, "changed node path filled anew");
    assert_eq!(std::fs::read_dir(&entries).unwrap().count(), 3, "default keep=3 evicted older entries");
    rig.term();
}

#[test]
fn a_failed_fill_publishes_nothing_and_the_installs_own_failure_stands() {
    if common::wall_test("a failed npm ci snapshot fill") {
        return;
    }
    let mut rig = Rig::new();
    let at = project(&rig, true);
    let repo = rig.t.root.join("mork-repo");
    git(&rig.fhome(), &["clone", "-q", "--bare", repo.to_str().unwrap(), "mirrors/mork"]);
    configure(&rig, NPM_CI);
    let (card, clone) = starting(&rig, "ex-1", &at);
    rig.put_cards(vec![card]);
    rig.put(vec![clone]);
    rig.start();

    let fills = fills(&rig, 1);
    let install = settled(&rig, "ex-1/install", 1).remove(0);
    assert!(matches!(install.settled, Some(Settlement::Failed { .. })), "{:?}", install.settled);
    assert!(!output(&rig, &install).contains("snapshot "), "{}", output(&rig, &install));
    assert_eq!(fills.len(), 1);
    assert!(fills[0].1.contains(": not published: its command exited with"), "{}", fills[0].1);
    let store = rig.fhome().join("snapshots/mork");
    assert!(!store.join("entries").exists());
    assert_eq!(std::fs::read_dir(store.join("staging")).unwrap().count(), 0);
    let clone = rig.fhome().join("clones/ex-1");
    assert!(!clone.join(".git/fallback-ran").exists() && !clone.join(".git/after-ran").exists());
    assert!(rig.state().cards["ex-1"].failed_job.is_some());
    rig.term();
}

#[test]
fn candidate_secret_scan_runs_before_any_fill_and_opt_out_stays_direct() {
    if common::wall_test("npm ci snapshot secret scan and opt-out") {
        return;
    }
    let mut rig = Rig::new();
    let first = project(&rig, false);
    let repo = rig.t.root.join("mork-repo");
    // A copied project secret file and a candidate commit that leaks it while changing an input (cache miss).
    std::fs::write(repo.join("secret.env"), "API_KEY=super-secret-token-986\n").unwrap();
    std::fs::write(repo.join("leaked.txt"), "super-secret-token-986\n").unwrap();
    std::fs::write(
        repo.join("scripts/prepare.cjs"),
        std::fs::read_to_string(repo.join("scripts/prepare.cjs")).unwrap() + "// leak\n",
    )
    .unwrap();
    let leaked = commit(&repo, "commit with secret");
    git(&rig.fhome(), &["clone", "-q", "--bare", repo.to_str().unwrap(), "mirrors/mork"]);
    let (_, checks_cfg) = checks_repo(&rig);
    let extra = format!("copy = [\"secret.env\"]\n{checks_cfg}");
    configure_with(&rig, NPM_CI, &extra, &[]);
    let _train_dir = train_checkout(&rig, &repo, "ex-sec", &leaked);
    let mut sec_card = train_card(&rig, "ex-sec", &first, &leaked);
    // A review entry holds on a secret hit without queuing a return bundle or waking an unscripted builder turn.
    sec_card.mode = Mode::Review;
    sec_card.review = Some(Box::new(mork_types::review::Review::default()));
    let sec_checks = Purpose::TrainRun {
        card: sec_card.id.clone(),
        commit: mork_types::Sha::new(&leaked),
        on: mork_types::Sha::new(&first),
        clone: 1,
        checks: true,
        test: None,
        unwalled: false,
        cargo_target: None,
    };
    rig.put_cards(vec![sec_card]);
    rig.put(vec![Change::PutOwedWork(sec_checks)]);
    rig.start();

    let sec_job = settled(&rig, "ex-sec/train", 1).remove(0);
    assert_eq!(sec_job.settled, Some(Settlement::Applied));
    assert!(sec_job.spec.argv.is_empty(), "secret scan ended the train run before launching bwrap");
    assert!(fills_now(&rig).is_empty(), "no snapshot fill started before the secret scan passed");
    let state = rig.state();
    assert!(state.owed_work.is_empty(), "secret hit held the entry without queuing follow-up work");
    assert_eq!(state.jobs.len(), 1, "only the train job ran for the secret hit");
    rig.term();

    // Without [projects.<name>.npm_ci], installs run `sh -c <install>` directly with no snapshot jobs.
    let toolchain = node_home().map_or_else(String::new, |home| {
        format!("toolchains = [{{ path = {:?}, bin = \"bin\" }}]\n", home.display().to_string())
    });
    rig.write_config(&rig.config(&format!("install = \"echo plain-install && touch .git/plain-ran\"\n{toolchain}")));
    let (plain_card, plain_clone) = starting(&rig, "ex-plain", &first);
    rig.put_cards(vec![plain_card]);
    rig.put(vec![plain_clone]);
    rig.start();

    let plain_job = settled(&rig, "ex-plain/install", 1).remove(0);
    assert_eq!(plain_job.settled, Some(Settlement::Applied), "{}", output(&rig, &plain_job));
    assert_eq!(plain_job.spec.argv.first().map(String::as_str), Some("sh"));
    assert!(!output(&rig, &plain_job).contains("snapshot "));
    assert!(rig.fhome().join("clones/ex-plain/.git/plain-ran").exists());
    assert!(fills_now(&rig).is_empty());
    // Let Rig::drop drain the base import that can still be running after the install settles.
}

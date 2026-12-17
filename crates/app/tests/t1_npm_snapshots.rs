// The npm ci snapshots in the wall (fac-986): a real offline npm project filled once in a staging job that sees no
// clone, then copied into each card's clone.

// why: test code: a failed unwrap is the test failing, which 1.12.4 leaves to tests.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, dead_code)]

mod common;

use std::path::{Path, PathBuf};
use std::time::Duration;

use common::builds::git;
use common::{Rig, wait_until};
use mork_core::state::Change;
use mork_types::card::{Mode, Stage};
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

fn configure(rig: &Rig, command: &str) {
    let toolchain = node_home().map_or_else(String::new, |home| {
        format!("toolchains = [{{ path = {:?}, bin = \"bin\" }}]\n", home.display().to_string())
    });
    let install = format!("{NPM_CI} && touch .git/fallback-ran");
    let after = "node scripts/prepare.cjs && touch .git/after-ran";
    rig.write_config(&rig.config(&format!(
        "install = {install:?}\n{toolchain}[projects.mork.npm_ci]\ncommand = {command:?}\n\
         inputs = [\"vendor/dep-1.0.0.tgz\", \"scripts/prepare.cjs\"]\nafter = {after:?}\n"
    )));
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

// The fills' job folders, oldest first, once `n` of them ended: a fill is no card's job, so the state loaded for a
// test no longer lists one that settled.
fn fills(rig: &Rig, n: usize) -> Vec<(PathBuf, String)> {
    let read = || {
        let mut dirs: Vec<PathBuf> = std::fs::read_dir(rig.fhome().join("jobs"))
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.file_name().unwrap().to_str().unwrap().contains("-mork-snapshot-"))
            .collect();
        dirs.sort();
        dirs.into_iter()
            .map(|d| (d.clone(), std::fs::read_to_string(d.join("out.jsonl")).unwrap_or_default()))
            .collect()
    };
    let ended = |fills: &Vec<(PathBuf, String)>| fills.iter().filter(|(_, out)| out.contains("published")).count();
    wait_until(&format!("{n} ended fills"), LONG, || ended(&read()) >= n);
    read()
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

    // After a restart the entry still serves its key with no fill, and a changed input fills another.
    rig.term();
    let ((three, clone_three), (four, clone_four)) = (starting(&rig, "ex-3", &first), starting(&rig, "ex-4", &second));
    rig.put_cards(vec![three, four]);
    rig.put(vec![clone_three, clone_four]);
    rig.start();
    restored(&rig, &clones.join("ex-3"), "ex-3/install");
    restored(&rig, &clones.join("ex-4"), "ex-4/install");
    assert_eq!(fills(&rig, 2).len(), 2);
    assert_eq!(std::fs::read_dir(&entries).unwrap().count(), 2);
    assert!(entry.join("manifest.json").is_file());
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

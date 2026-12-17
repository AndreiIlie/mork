// why: a failed fixture or assertion must fail the test.
#![allow(clippy::unwrap_used)]

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
use std::path::{Path, PathBuf};

use mork_types::config::NpmCi;

use super::*;
use crate::paths::Home;

fn temp(what: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("{what}-{}", crate::random::uuid().unwrap()));
    fs::create_dir(&dir).unwrap();
    dir
}

fn files(pairs: &[(&str, Option<&str>)]) -> key::Files {
    pairs.iter().map(|(p, e)| ((*p).to_owned(), e.map(str::to_owned))).collect()
}

fn contents(pairs: &[(&str, &str)]) -> mork_types::review::Contents {
    pairs.iter().map(|(p, e)| ((*p).to_owned(), (*e).to_owned())).collect()
}

const ABSENT: &str = "000000 0000";

#[test]
fn the_key_changes_with_each_thing_the_tree_depends_on() {
    let base = files(&[("package.json", Some("100644 a")), (".npmrc", None)]);
    let of = |project, command, files: &key::Files, host: &[&str]| key::key(project, command, files, host);
    let key = of("p", "npm ci", &base, &["node 1", "s"]);
    assert_eq!(key.len(), 32);
    assert_eq!(key, of("p", "npm ci", &base, &["node 1", "s"]));
    let present = files(&[("package.json", Some("100644 a")), (".npmrc", Some("100644 b"))]);
    let executable = files(&[("package.json", Some("100755 a")), (".npmrc", None)]);
    let others = [
        of("q", "npm ci", &base, &["node 1", "s"]),
        of("p", "npm ci --no-audit", &base, &["node 1", "s"]),
        of("p", "npm ci", &present, &["node 1", "s"]),
        of("p", "npm ci", &executable, &["node 1", "s"]),
        of("p", "npm ci", &base, &["node 2", "s"]),
        of("p", "npm ci", &base, &["node 1", "t"]),
    ];
    let distinct: BTreeSet<&String> = others.iter().chain([&key]).collect();
    assert_eq!(distinct.len(), others.len() + 1);
}

#[test]
fn settings_enter_the_key_as_a_digest_alone() {
    let env = |token: &str| {
        BTreeMap::from([
            ("NPM_CONFIG_//registry/:_authToken".to_owned(), token.to_owned()),
            ("OTHER".into(), "x".into()),
        ])
    };
    let digest = key::settings(&env("dummy-secret-value"));
    assert!(!digest.contains("dummy-secret-value"), "{digest}");
    assert_ne!(digest, key::settings(&env("another")));
    let mut other = env("dummy-secret-value");
    other.insert("OTHER".into(), "y".into());
    assert_ne!(digest, key::settings(&other));
    // Telemetry variables are withheld from the fill and never alter its key.
    let mut with_otel = env("dummy-secret-value");
    with_otel.insert("OTEL_EXPORTER_OTLP_HEADERS".into(), "Authorization=Bearer dummy".into());
    with_otel.insert("CLAUDE_CODE_ENABLE_TELEMETRY".into(), "1".into());
    assert_eq!(digest, key::settings(&with_otel));
    let manifest = Manifest { key: "k".into(), files: files(&[]), size: tree::Size::default() };
    let kept: Vec<String> = serde_json::to_value(&manifest).unwrap().as_object().unwrap().keys().cloned().collect();
    assert_eq!(kept, ["files", "key", "size"]);
}

#[test]
fn a_commit_is_keyed_only_with_regular_inputs_and_no_shrinkwrap() {
    let ok = contents(&[
        ("package.json", "100644 a"),
        ("package-lock.json", "100644 b"),
        ("npm-shrinkwrap.json", ABSENT),
        (".npmrc", ABSENT),
        ("hook.cjs", "100755 c"),
    ]);
    let keyed = key::files(&ok).unwrap();
    assert_eq!(keyed["npm-shrinkwrap.json"], None);
    assert_eq!(keyed[".npmrc"], None);
    assert_eq!(keyed["hook.cjs"].as_deref(), Some("100755 c"));
    let with = |path: &str, entry: &str| {
        let mut c = ok.clone();
        c.insert(path.into(), entry.into());
        key::files(&c)
    };
    assert!(with("npm-shrinkwrap.json", "100644 d").is_err());
    assert!(with("package-lock.json", ABSENT).is_err());
    assert!(with("package.json", ABSENT).is_err());
    assert!(with("hook.cjs", "120000 e").is_err());
    assert!(with("hook.cjs", "160000 e").is_err());
}

#[test]
fn local_sources_outside_the_keyed_files_are_unsupported() {
    let keyed = files(&[("vendor/dep.tgz", Some("100644 a")), ("gone.tgz", None)]);
    let lock = |packages: &str| format!(r#"{{"lockfileVersion":3,"packages":{packages}}}"#);
    let why = |package: &str, lock: &str| key::unsupported(package.as_bytes(), lock.as_bytes(), &keyed);
    let plain = lock(r#"{"":{},"node_modules/a":{"resolved":"https://r/a.tgz"}}"#);
    assert_eq!(why("{}", &plain), None);
    assert_eq!(why("{}", &lock(r#"{"node_modules/d":{"resolved":"file:vendor/dep.tgz"}}"#)), None);
    assert_eq!(why("{}", &lock(r#"{"node_modules/d":{"resolved":"file:./vendor/dep.tgz"}}"#)), None);
    assert!(why(r#"{"workspaces":["packages/*"]}"#, &plain).is_some());
    assert!(why("{}", &lock(r#"{"node_modules/l":{"resolved":"local","link":true}}"#)).is_some());
    assert!(why("{}", &lock(r#"{"node_modules/d":{"resolved":"file:other.tgz"}}"#)).is_some());
    assert!(why("{}", &lock(r#"{"node_modules/d":{"resolved":"file:gone.tgz"}}"#)).is_some());
    assert!(why("{}", r#"{"lockfileVersion":1,"dependencies":{}}"#).is_some());
    assert!(why("not json", &plain).is_some());
    assert!(why("{}", "not json").is_some());
}

#[test]
fn the_toolchain_follows_npms_package_behind_its_launcher() {
    let dir = temp("snapshot-toolchain");
    let (bin, package) = (dir.join("bin"), dir.join("lib/node_modules/npm"));
    fs::create_dir_all(&bin).unwrap();
    fs::create_dir_all(package.join("bin")).unwrap();
    fs::write(bin.join("node"), "node").unwrap();
    fs::write(package.join("bin/npm-cli.js"), "cli").unwrap();
    fs::write(package.join("package.json"), r#"{"name":"npm","version":"11.0.0"}"#).unwrap();
    symlink("../lib/node_modules/npm/bin/npm-cli.js", bin.join("npm")).unwrap();
    let path = format!("/nonexistent:{}", bin.display());

    let first = key::toolchain(&path).unwrap();
    assert!(first.contains("11.0.0"), "{first}");
    assert_eq!(key::toolchain(&path).unwrap(), first);
    fs::write(package.join("package.json"), r#"{"name":"npm","version":"11.0.1"}"#).unwrap();
    let upgraded = key::toolchain(&path).unwrap();
    assert_ne!(upgraded, first);
    fs::write(bin.join("node"), "another node").unwrap();
    assert_ne!(key::toolchain(&path).unwrap(), upgraded);

    fs::remove_file(bin.join("npm")).unwrap();
    fs::write(bin.join("npm"), "#!/bin/sh\nexec elsewhere").unwrap();
    assert_eq!(key::toolchain(&path), None);
    fs::remove_file(bin.join("node")).unwrap();
    assert_eq!(key::toolchain(&path), None);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn the_table_is_refused_unless_it_is_npm_ci_on_files_inside_the_repository() {
    let table = |command: &str, input: &str, after: &str, keep| NpmCi {
        command: command.into(),
        inputs: vec![input.into()],
        after: after.into(),
        keep,
    };
    let key = |n: NpmCi, install| key::refused(&n, install).map(|(key, _)| key);
    assert_eq!(key(table("npm ci --no-audit", "a/b.cjs", "true", 1), true), None);
    assert_eq!(key(table("npm install", "a", "true", 1), true), Some("command"));
    assert_eq!(key(table("npm cid", "a", "true", 1), true), Some("command"));
    for bad in ["/abs", "../up", "a/../b", "./a", "", "a/"] {
        assert_eq!(key(table("npm ci", bad, "true", 1), true), Some("inputs"), "{bad}");
    }
    assert_eq!(key(table("npm ci", "a", " ", 1), true), Some("after"));
    assert_eq!(key(table("npm ci", "a", "true", 0), true), Some("keep"));
    assert_eq!(key(table("npm ci", "a", "true", 1), false), Some("command"));
}

#[test]
fn config_parse_accepts_valid_npm_ci_table_and_refuses_each_invalid_field() {
    let base = |install: &str, npm_ci: &str| {
        format!(
            "[mork]\n[git]\nauthor = 'Test <test@example.invalid>'\n\
             [projects.web]\nrepo = '/repo'\ntest = 'true'\nboard = {{ kind = 'markdown', path = '/board' }}\n\
             {install}\n[projects.web.npm_ci]\n{npm_ci}\n"
        )
    };
    let ok = crate::config::parse(&base(
        "install = 'npm ci'",
        "command = 'npm ci --no-audit'\ninputs = ['.puppeteerrc.cjs']\nafter = 'node prep.cjs'",
    ))
    .unwrap();
    let cfg = ok.projects["web"].npm_ci.as_ref().unwrap();
    assert_eq!(cfg.keep, 3);
    assert_eq!(cfg.inputs, [".puppeteerrc.cjs"]);

    let custom =
        crate::config::parse(&base("install = 'npm ci'", "command = 'npm ci'\nafter = 'true'\nkeep = 5")).unwrap();
    assert_eq!(custom.projects["web"].npm_ci.as_ref().unwrap().keep, 5);

    let refused = [
        ("install = 'npm ci'", "command = 'npm install'\nafter = 'true'", "npm ci"),
        ("install = 'npm ci'", "command = 'npm ci'\ninputs = ['../escape']\nafter = 'true'", "inputs"),
        ("install = 'npm ci'", "command = 'npm ci'\ninputs = ['/abs']\nafter = 'true'", "inputs"),
        ("install = 'npm ci'", "command = 'npm ci'\ninputs = ['./dot']\nafter = 'true'", "inputs"),
        ("install = 'npm ci'", "command = 'npm ci'\ninputs = ['dir/']\nafter = 'true'", "inputs"),
        ("install = 'npm ci'", "command = 'npm ci'\nafter = '   '", "after"),
        ("install = 'npm ci'", "command = 'npm ci'\nafter = 'true'\nkeep = 0", "keep"),
        ("", "command = 'npm ci'\nafter = 'true'", "install"),
    ];
    for (install, npm_ci, expected) in refused {
        let err = crate::config::parse(&base(install, npm_ci)).unwrap_err().to_string();
        assert!(err.contains(expected), "{npm_ci} -> {err}");
    }
}

// A tree as npm leaves one: a dotfile, an executable, a read-only folder and a link in `.bin`.
fn modules(root: &Path) {
    fs::create_dir_all(root.join("dep/sealed")).unwrap();
    fs::create_dir(root.join(".bin")).unwrap();
    fs::write(root.join(".package-lock.json"), "{}").unwrap();
    fs::write(root.join("dep/cli.js"), "#!/usr/bin/env node\n").unwrap();
    fs::set_permissions(root.join("dep/cli.js"), fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(root.join("dep/sealed/data"), "data").unwrap();
    fs::set_permissions(root.join("dep/sealed"), fs::Permissions::from_mode(0o555)).unwrap();
    symlink("../dep/cli.js", root.join(".bin/dep")).unwrap();
}

#[test]
fn only_a_tree_that_stays_inside_itself_may_be_published() {
    let dir = temp("snapshot-tree");
    let root = dir.join("node_modules");
    modules(&root);
    assert_eq!(tree::check(&root).unwrap(), tree::Size { entries: 7, bytes: 2 + 20 + 4 });
    let refused = |name: &str, plant: &dyn Fn(&Path)| {
        let at = root.join("dep").join(name);
        plant(&at);
        let why = tree::check(&root);
        fs::remove_file(&at).unwrap();
        assert!(why.is_err(), "{name}");
    };
    refused("absolute", &|at| symlink("/etc/passwd", at).unwrap());
    refused("above", &|at| symlink("../../outside", at).unwrap());
    refused("through", &|at| symlink("sealed/../../..", at).unwrap());
    refused("socket", &|at| drop(std::os::unix::net::UnixListener::bind(at).unwrap()));
    refused("setuid", &|at| {
        fs::write(at, "").unwrap();
        fs::set_permissions(at, fs::Permissions::from_mode(0o4755)).unwrap();
    });
    symlink("../.bin", root.join("dep/inside")).unwrap();
    assert!(tree::check(&root).is_ok());
    symlink(&root, dir.join("linked")).unwrap();
    assert!(tree::check(&dir.join("linked")).is_err());
    tree::remove(&dir).unwrap();
}

#[test]
fn a_copy_is_whole_and_shares_nothing_with_its_source() {
    let dir = temp("snapshot-copy");
    let (from, to) = (dir.join("from"), dir.join("to"));
    modules(&from);
    let size = tree::copy(&from, &to).unwrap();
    assert_eq!(size, tree::check(&from).unwrap());
    assert_eq!(tree::check(&to).unwrap(), size);
    assert_eq!(fs::read_link(to.join(".bin/dep")).unwrap(), Path::new("../dep/cli.js"));
    assert_eq!(fs::read_to_string(to.join(".package-lock.json")).unwrap(), "{}");
    let mode = |p: PathBuf| fs::symlink_metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(to.join("dep/cli.js")), 0o755);
    assert_eq!(mode(to.join("dep/sealed")), 0o555);
    assert_ne!(
        fs::metadata(to.join("dep/cli.js")).unwrap().ino(),
        fs::metadata(from.join("dep/cli.js")).unwrap().ino()
    );
    fs::write(to.join(".bin/dep"), "changed through the link").unwrap();
    assert_eq!(fs::read_to_string(from.join("dep/cli.js")).unwrap(), "#!/usr/bin/env node\n");

    symlink(&from, dir.join("planted")).unwrap();
    tree::remove(&dir.join("planted")).unwrap();
    assert!(from.join("dep/cli.js").exists());
    tree::remove(&dir.join("missing")).unwrap();
    // Read-only directories preserved by copy are removed cleanly without EACCES.
    tree::remove(&to).unwrap();
    assert!(!to.exists());
    tree::remove(&dir).unwrap();
}

fn staged(store: &Store, name: &str, key: &str) -> PathBuf {
    let manifest = Manifest { key: key.into(), files: files(&[]), size: tree::Size::default() };
    let input = Input { path: "scripts/hook.cjs".into(), executable: true, bytes: b"hook".to_vec() };
    let staging = store.stage(name, &[input], &manifest).unwrap();
    let work = staging.join("work");
    assert_eq!(fs::metadata(work.join("scripts/hook.cjs")).unwrap().permissions().mode() & 0o777, 0o755);
    fs::create_dir_all(work.join("node_modules/dep")).unwrap();
    fs::write(work.join("node_modules/dep/index.js"), name).unwrap();
    staging
}

#[test]
fn the_first_publish_wins_and_a_broken_entry_makes_way() {
    let dir = temp("snapshot-publish");
    let store = Store::new(&Home::new(&dir), "p");
    assert!(!store.has("k1"));
    assert_eq!(store.publish(&staged(&store, "first", "k1")), Ok(true));
    assert!(store.has("k1"));
    assert_eq!(manifest(&store.entry("k1")).unwrap().size, tree::Size { entries: 2, bytes: 5 });
    assert_eq!(store.publish(&staged(&store, "second", "k1")), Ok(false));
    let kept = store.entry("k1").join("node_modules/dep/index.js");
    assert_eq!(fs::read_to_string(&kept).unwrap(), "first");

    // What an interrupted eviction leaves: the tree without its manifest.
    fs::remove_file(store.entry("k1").join("manifest.json")).unwrap();
    assert!(!store.has("k1"));
    assert_eq!(store.publish(&staged(&store, "third", "k1")), Ok(true));
    assert_eq!(fs::read_to_string(&kept).unwrap(), "third");
    // Another key's manifest, or one that is no JSON, is no entry either.
    fs::rename(store.entry("k1"), store.entry("k2")).unwrap();
    assert!(!store.has("k2"));
    fs::write(store.entry("k2").join("manifest.json"), "{").unwrap();
    assert!(!store.has("k2"));

    let escaping = staged(&store, "escaping", "k3");
    symlink("/etc", escaping.join("work/node_modules/dep/etc")).unwrap();
    assert!(store.publish(&escaping).is_err());
    let failed = staged(&store, "failed", "k4");
    fs::remove_dir_all(failed.join("work/node_modules")).unwrap();
    assert!(store.publish(&failed).is_err());
    assert!(!store.has("k3") && !store.has("k4"));
    assert!(!store.entry("k3").exists() && !store.entry("k4").exists());

    // A stray file at the entry path makes way; an unrecoverable rename error returns Err, never Ok(false).
    fs::write(store.entry("k5"), "stray").unwrap();
    assert_eq!(store.publish(&staged(&store, "over-file", "k5")), Ok(true));
    let blocked = staged(&store, "blocked", "k6");
    fs::set_permissions(store.entries(), fs::Permissions::from_mode(0o555)).unwrap();
    let err = store.publish(&blocked);
    fs::set_permissions(store.entries(), fs::Permissions::from_mode(0o755)).unwrap();
    assert!(err.is_err(), "{err:?}");
    assert!(!store.has("k6"));
    tree::remove(&dir).unwrap();
}

#[test]
fn read_only_folders_clear_on_broken_publish_eviction_staging_and_sweep() {
    let dir = temp("snapshot-readonly");
    let home = Home::new(&dir);
    let store = Store::new(&home, "p");
    let make_ro = |name: &str, key: &str| {
        let manifest = Manifest { key: key.into(), files: files(&[]), size: tree::Size::default() };
        let staging = store.stage(name, &[], &manifest).unwrap();
        modules(&staging.join("work/node_modules"));
        staging
    };
    let s1 = make_ro("s1", "k1");
    assert_eq!(store.publish(&s1), Ok(true));
    store.remove_staging(&s1);
    assert!(!s1.exists());
    // A broken entry with a 0o555 folder makes way for a new publish.
    fs::remove_file(store.entry("k1").join("manifest.json")).unwrap();
    let s2 = make_ro("s2", "k1");
    assert_eq!(store.publish(&s2), Ok(true));
    store.remove_staging(&s2);
    // Eviction and sweep clear 0o555 trees in entries and stale staging folders.
    let stale = make_ro("stale", "k2");
    sweep(&home, &BTreeMap::from([("p".to_owned(), 0)]), &BTreeSet::new());
    assert!(!store.entry("k1").exists());
    assert!(!stale.exists());
    tree::remove(&dir).unwrap();
}

#[test]
fn eviction_keeps_the_most_recently_used_and_the_sweep_clears_the_rest() {
    let dir = temp("snapshot-evict");
    let home = Home::new(&dir);
    let store = Store::new(&home, "p");
    let old = std::time::SystemTime::UNIX_EPOCH;
    for (n, key) in ["k1", "k2", "k3"].into_iter().enumerate() {
        assert_eq!(store.publish(&staged(&store, key, key)), Ok(true));
        let used = fs::File::options().write(true).open(store.entry(key).join("used")).unwrap();
        used.set_modified(old + std::time::Duration::from_secs(n as u64)).unwrap();
    }
    store.touch("k1");
    fs::create_dir_all(store.entry("broken").join("node_modules")).unwrap();
    store.evict(2);
    assert!(store.has("k1") && store.has("k3") && !store.has("k2"));
    assert!(!store.entry("k2").exists() && !store.entry("broken").exists());

    let other = Store::new(&home, "dropped");
    assert_eq!(other.publish(&staged(&other, "x", "k9")), Ok(true));
    let (live, stale) = (staged(&store, "live", "k5"), staged(&store, "stale", "k6"));
    sweep(&home, &BTreeMap::from([("p".to_owned(), 1)]), &BTreeSet::from([live.clone()]));
    assert!(live.exists() && !stale.exists());
    assert!(store.has("k1") && !store.has("k3") && !other.has("k9"));
    store.remove_staging(&dir);
    assert!(dir.exists());
    store.remove_staging(&live);
    assert!(!live.exists());
    fs::remove_dir_all(dir).unwrap();
}

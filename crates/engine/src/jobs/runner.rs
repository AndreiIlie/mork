//! The merge train's work in a disposable clone of a card's own (fac-68), inside its wall: the candidate is made
//! from the mirror's commits, never touching the card's branch; each run writes what the engine reads into `io/`.

use std::ffi::OsStr;
use std::io::{Read, Seek, SeekFrom};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::process::{Command, Stdio};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::work::{BundleIn, NO_HOOKS, Order, WorkError, dirty_paths, git_bytes, io_err, sh, write};

/// A final run's checks: their command, and the base they run against.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FinalChecks {
    pub command: String,
    pub base: String,
}

/// A run on its project's shared Cargo target: the target's folder and the configured copies Cargo may read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CargoInputs {
    pub target: String,
    pub copies: Vec<String>,
}

// The queue's git runs no hook and no fsmonitor: its merges are no agent's, and its reads of the
// checkout are the engine's own, not what a planted command says.
fn git(dir: &Path, args: &[&str]) -> Result<String, WorkError> {
    super::work::git_no_hooks(dir, args)
}

fn fetch_in(dir: &Path, b: &BundleIn) -> Result<(), WorkError> {
    let spec = format!("+{}:{}", b.r#ref, b.into);
    git(dir, &["fetch", "-q", "--no-tags", &b.bundle, &spec]).map(|_| ())
}

fn head(dir: &Path) -> Option<String> {
    git(dir, &["rev-parse", "--verify", "-q", "HEAD"]).ok().filter(|h| h.len() == 40)
}

fn porcelain(dir: &Path, untracked: &str) -> Result<Vec<String>, WorkError> {
    git(dir, &["status", "--porcelain=v1", "-z", untracked]).map(|z| dirty_paths(&z))
}

// `what` merged in with `git merge --no-ff`, as a join is, unless one holds the other (a
// base past the head: its move refuses it, 4.11.3); a conflict's paths, its merge aborted.
fn merge_in(dir: &Path, what: &str, message: &str) -> Result<Vec<String>, WorkError> {
    let ancestor = |a: &str, b: &str| git(dir, &["merge-base", "--is-ancestor", a, b]).is_ok();
    if ancestor(what, "HEAD") || ancestor("HEAD", what) {
        return Ok(Vec::new());
    }
    if git(dir, &["merge", "-q", "--no-ff", "-m", message, what]).is_ok() {
        return Ok(Vec::new());
    }
    let list = git(dir, &["diff", "--name-only", "--diff-filter=U"]).unwrap_or_default();
    git(dir, &["merge", "--abort"])?;
    Ok(list.lines().map(str::to_owned).collect())
}

/// The candidate, in an empty folder: the branch at the commit pushed last or the head, the head merged in, then the
/// commit made and bundled out for the mirror. A conflict is named, its merge aborted.
pub fn candidate(dir: &Path, io: &Path, order: &Order) -> Result<(), WorkError> {
    let Order::Candidate { head: h, on, pushed, branch, base, exclude } = order else {
        return Err(WorkError::Order("not a candidate".into()));
    };
    git(dir, &["init", "-q"])?;
    if !exclude.is_empty() {
        let lines: String = exclude.iter().map(|f| format!("/{}\n", f.trim_start_matches('/'))).collect();
        std::fs::write(dir.join(".git/info/exclude"), lines).map_err(io_err("info/exclude"))?;
    }
    for b in [Some(h), Some(on), pushed.as_ref()].into_iter().flatten() {
        fetch_in(dir, b)?;
    }
    // On the commit pushed last unless the head holds it: a push is never forced (4.10.1).
    let ancestor = |a: &str, b: &str| git(dir, &["merge-base", "--is-ancestor", a, b]).is_ok();
    let last = pushed.as_ref().filter(|b| !ancestor(&b.into, &h.into));
    git(dir, &["checkout", "-q", "-b", branch, &last.unwrap_or(h).into])?;
    let mut conflicts = Vec::new();
    if last.is_some() {
        conflicts = merge_in(dir, &h.into, &format!("Merge the head of {branch} into it"))?;
    }
    let into_pushed = !conflicts.is_empty();
    if conflicts.is_empty() {
        conflicts = merge_in(dir, &on.into, &format!("Merge {base} into {branch}"))?;
    }
    if !conflicts.is_empty() {
        let made = json!({"conflicts": conflicts, "into_pushed": into_pushed, "commit": null, "tree": null});
        return write(io, "made.json", &made);
    }
    let made = head(dir);
    let tree = git(dir, &["rev-parse", "HEAD^{tree}"]).ok();
    let mut not = vec![format!("^{}", h.into), format!("^{}", on.into)];
    not.extend(pushed.as_ref().map(|b| format!("^{}", b.into)));
    let mut count = vec!["rev-list", "--count", "HEAD"];
    count.extend(not.iter().map(String::as_str));
    let new = git(dir, &count).is_ok_and(|n| n.trim() != "0");
    if new {
        let out = io.join("out.bundle").display().to_string();
        let mut args = vec!["bundle", "create", "-q", out.as_str(), branch.as_str()];
        args.extend(not.iter().map(String::as_str));
        git(dir, &args)?;
    }
    write(io, "made.json", &json!({"conflicts": [], "commit": made, "tree": tree}))
}

fn checkout(dir: &Path) -> Result<Value, WorkError> {
    let tracked = porcelain(dir, "--untracked-files=no")?.is_empty();
    let all = porcelain(dir, "--untracked-files=all")?.is_empty();
    let tree = git(dir, &["rev-parse", "HEAD^{tree}"]).ok();
    Ok(json!({"head": head(dir), "tree": tree, "tracked_clean": tracked, "clean": all}))
}

// Its whole output goes to `io/suite.out`; the result keeps its tail, as a review card's suite's.
fn suite(dir: &Path, io: &Path, test: &str, phase: Option<&str>) -> Result<(Option<i32>, String), WorkError> {
    let path = io.join("suite.out");
    // Made anew, never the install's truncated: the engine reads the suite's as it grows (fac-697).
    match std::fs::remove_file(&path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(io_err("suite.out")(e)),
        _ => {}
    }
    let out = std::fs::File::create(&path).map_err(io_err("suite.out"))?;
    let err = out.try_clone().map_err(io_err("suite.out"))?;
    let mut sh = Command::new("sh");
    if let Some(phase) = phase {
        sh.env("MORK_TRAIN_PHASE", phase);
    }
    let tmp = (phase == Some("unwalled"))
        .then(|| super::folder::ShortTemp::new(&std::env::temp_dir()))
        .transpose()
        .map_err(io_err("the host suite's temporary alias"))?;
    if let Some(tmp) = &tmp {
        sh.env("TMPDIR", tmp.path());
    }
    let status = sh
        .args(["-c", test])
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(out)
        .stderr(err)
        .status()
        .map_err(io_err("the suite"))?;
    Ok((status.code(), tail(io)))
}

// The most of the output's end the tail is read from: the whole of a noisy run is never held (fac-970).
const TAIL_WINDOW: u64 = 256 * 1024;

// The last 60 lines of `suite.out` under `io`, the first of them cut where the window starts inside it.
fn tail(io: &Path) -> String {
    let read = || -> std::io::Result<Vec<u8>> {
        let mut file = crate::files::regular_file_beneath(io, Path::new("suite.out"))?;
        let start = file.metadata()?.len().saturating_sub(TAIL_WINDOW);
        file.seek(SeekFrom::Start(start))?;
        let mut bytes = Vec::new();
        file.take(TAIL_WINDOW).read_to_end(&mut bytes)?;
        Ok(bytes)
    };
    let bytes = read().unwrap_or_default();
    let text = String::from_utf8_lossy(&bytes);
    let tail: Vec<&str> = text.lines().rev().take(60).collect();
    tail.into_iter().rev().collect::<Vec<_>>().join("\n")
}

/// Runs the install, checks and suite only on the expected clean candidate, recording its state before and after.
pub(super) fn final_run(dir: &Path, io: &Path, order: &Order) -> Result<(), WorkError> {
    let Order::Final { expect, install, checks, test, phase, cargo, restore } = order else {
        return Err(WorkError::Order("not a train's run".into()));
    };
    let phase = phase.as_deref();
    let before = checkout(dir)?;
    let ready = before["head"].as_str() == Some(expect.as_str()) && before["clean"].as_bool() == Some(true);
    if let Some(cargo) = cargo.as_ref().filter(|_| ready) {
        warm_inputs(dir, expect, cargo)?;
    }
    let (mut checks_exit, mut ran, mut exit, mut output) = (None, false, None, String::new());
    let mut checks_output = String::new();
    // The project's install first, in a clone just made: its failure is told as its own, no suite having run.
    if let Some(i) = install.as_deref().filter(|_| ready) {
        let i = restore.as_ref().map_or(i, |r| super::restore::command(dir, i, r));
        let (code, words) = suite(dir, io, i, None)?;
        if code != Some(0) {
            let j = json!({"before": before, "after": checkout(dir)?, "checks_exit": null, "ran": false,
                           "exit": null, "output": "", "install": {"exit": code, "output": words}});
            return write(io, "final.json", &j);
        }
    }
    if ready {
        if let Some(k) = checks {
            let json_out = io.join("final-checks.json").display().to_string();
            let (code, words) = sh(dir, &k.command, &["--base", &k.base, "--json", &json_out]);
            checks_exit = Some(code);
            if code == 1 {
                checks_output = words;
            }
        }
        if let Some(t) = test {
            (exit, output) = suite(dir, io, t, phase)?;
            ran = true;
        }
    }
    let after = checkout(dir)?;
    let j = json!({"before": before, "after": after, "checks_exit": checks_exit, "checks_output": checks_output, "ran": ran, "exit": exit,
                   "output": output, "phase": phase.filter(|_| ran)});
    write(io, "final.json", &j)
}

// The candidate may have been checked out before the Cargo target's last build. A later run of the same candidate
// skips the refresh while the target's last refresh was its own, so its earlier build stays fresh.
fn warm_inputs(dir: &Path, expect: &str, cargo: &CargoInputs) -> Result<(), WorkError> {
    let mark = Path::new(&cargo.target).join(".mork-inputs");
    let mine = format!("{}\n{expect}\n", dir.display());
    if std::fs::read_to_string(&mark).is_ok_and(|last| last == mine) {
        return Ok(());
    }
    let args = [NO_HOOKS.as_slice(), &["ls-files", "--stage", "-z"]].concat();
    refresh_inputs(dir, &git_bytes(dir, &args)?, &cargo.copies, crate::clock::system_time())?;
    std::fs::write(&mark, mine).map_err(io_err(mark.display().to_string()))
}

fn refresh_inputs(dir: &Path, index: &[u8], copies: &[String], now: std::time::SystemTime) -> Result<(), WorkError> {
    let tracked = index.split(|&b| b == 0).filter_map(|entry| {
        let tab = entry.iter().position(|&b| b == b'\t')?;
        let (info, path) = (&entry[..tab], &entry[tab + 1..]);
        // A symlink's target is only an input we can touch if it is itself in the clone's file list.
        info.starts_with(b"100").then(|| Path::new(OsStr::from_bytes(path)))
    });
    let root = std::fs::File::open(dir).map_err(io_err(dir.display().to_string()))?;
    let copied = copies.iter().map(|p| (Path::new(p), true));
    for (path, copy) in tracked.map(|path| (path, false)).chain(copied) {
        let file = match mork_sys::open_file_beneath(&root, path) {
            // The configured copy list can change after the candidate was prepared.
            Err(e) if copy && e.kind() == std::io::ErrorKind::NotFound => continue,
            result => result.map_err(io_err(path.display().to_string()))?,
        };
        crate::files::require_regular(file)
            .and_then(|f| f.set_modified(now))
            .map_err(io_err(path.display().to_string()))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    // why: a failed fixture or assertion must fail the test.
    #![allow(clippy::unwrap_used)]

    use super::super::work::git;
    use super::*;
    use std::fs;
    use std::time::{Duration, UNIX_EPOCH};

    #[test]
    fn the_tail_is_the_last_lines_of_the_outputs_end_alone() {
        let temp = std::env::temp_dir().join(format!("suite-tail-{}", crate::random::uuid().unwrap()));
        fs::create_dir(&temp).unwrap();
        let lines = |n: std::ops::RangeInclusive<u32>| n.map(|n| format!("line {n}\n")).collect::<String>();
        let last = lines(41..=100);

        fs::write(temp.join("suite.out"), lines(1..=100)).unwrap();
        assert_eq!(tail(&temp), last.trim_end());
        let noise = "x".repeat(2 * usize::try_from(TAIL_WINDOW).unwrap());
        fs::write(temp.join("suite.out"), format!("{noise}\n{}", lines(1..=100))).unwrap();
        assert_eq!(tail(&temp), last.trim_end());
        fs::remove_dir_all(temp).unwrap();
    }

    // fac-986: a train run copies its snapshot where its install ran, and the install's failure path is the copy's.
    #[test]
    fn a_final_run_restores_its_snapshot_in_place_of_the_install() {
        use crate::snapshots::{Manifest, Store, tree};
        let temp = std::env::temp_dir().join(format!("final-restore-{}", crate::random::uuid().unwrap()));
        let (dir, io) = (temp.join("clone"), temp.join("io"));
        fs::create_dir_all(&dir).unwrap();
        fs::create_dir(&io).unwrap();
        git(&dir, &["init", "-q"]).unwrap();
        fs::write(dir.join("package.json"), "{}").unwrap();
        fs::write(dir.join(".gitignore"), "node_modules\n").unwrap();
        git(&dir, &["add", "."]).unwrap();
        git(&dir, &["-c", "user.name=T", "-c", "user.email=t@example.invalid", "commit", "-q", "-m", "c"]).unwrap();
        let head = git(&dir, &["rev-parse", "HEAD"]).unwrap();
        let blob = git(&dir, &["rev-parse", "HEAD:package.json"]).unwrap();
        let files: crate::snapshots::key::Files = [("package.json".to_owned(), Some(format!("100644 {blob}")))].into();
        let store = Store::new(&crate::paths::Home::new(temp.join("home")), "p");
        let manifest = Manifest { key: "k".into(), files: files.clone(), size: tree::Size::default() };
        let staging = store.stage("fill", &[], &manifest).unwrap();
        fs::create_dir_all(staging.join("work/node_modules")).unwrap();
        fs::write(staging.join("work/node_modules/dep.js"), "dep").unwrap();
        assert_eq!(store.publish(&staging), Ok(true));
        let entry = store.entry("k").display().to_string();
        let order = |after: &str, key: &str| Order::Final {
            expect: head.clone(),
            install: Some("echo installed > .git/installed".into()),
            checks: None,
            test: Some("test -f node_modules/dep.js && ! test -e node_modules/junk".into()),
            phase: None,
            cargo: None,
            restore: Some(super::super::restore::Restore {
                key: key.into(),
                entry: entry.clone(),
                files: files.clone(),
                after: after.into(),
            }),
        };
        let report = || serde_json::from_str::<Value>(&fs::read_to_string(io.join("final.json")).unwrap()).unwrap();

        // An earlier run's tree is replaced, the per-checkout command runs, and the install doesn't.
        fs::create_dir(dir.join("node_modules")).unwrap();
        fs::write(dir.join("node_modules/junk"), "junk").unwrap();
        final_run(&dir, &io, &order("echo after > .git/after", "k")).unwrap();
        assert_eq!((&report()["ran"], &report()["exit"]), (&json!(true), &json!(0)), "{}", report());
        assert!(dir.join(".git/after").exists() && !dir.join(".git/installed").exists());
        // The per-checkout command's failure is told as the install's is, no suite having run.
        final_run(&dir, &io, &order("echo broken; exit 3", "k")).unwrap();
        assert_eq!((&report()["ran"], &report()["install"]["exit"]), (&json!(false), &json!(3)), "{}", report());
        // An entry that can't be used leaves the install to run and decide.
        final_run(&dir, &io, &order("exit 3", "another")).unwrap();
        assert_eq!((&report()["ran"], &report()["install"]), (&json!(true), &Value::Null), "{}", report());
        assert!(dir.join(".git/installed").exists());
        fs::remove_dir_all(temp).unwrap();
    }

    #[test]
    fn cargo_input_refresh_leaves_link_targets_alone() {
        let temp = std::env::temp_dir().join(format!("cargo-inputs-{}", crate::random::uuid().unwrap()));
        fs::create_dir(&temp).unwrap();
        let dir = temp.as_path();
        let source = dir.join("main.rs");
        let copy = dir.join("copied");
        let skipped = dir.join("skipped");
        for p in [&source, &copy, &skipped] {
            fs::write(p, "input").unwrap();
            fs::File::open(p).unwrap().set_modified(UNIX_EPOCH).unwrap();
        }
        std::os::unix::fs::symlink(&skipped, dir.join("link")).unwrap();

        let index = b"100644 hash 0\tmain.rs\x00120000 hash 0\tlink\x00";
        let now = UNIX_EPOCH + Duration::from_secs(300);
        refresh_inputs(dir, index, &["copied".into()], now).unwrap();

        assert_eq!(fs::metadata(source).unwrap().modified().unwrap(), now);
        assert_eq!(fs::metadata(copy).unwrap().modified().unwrap(), now);
        assert_eq!(fs::metadata(skipped).unwrap().modified().unwrap(), UNIX_EPOCH);
        fs::remove_dir_all(temp).unwrap();
    }

    #[test]
    fn cargo_input_refresh_skips_the_targets_own_last_candidate() {
        let temp = std::env::temp_dir().join(format!("cargo-warm-{}", crate::random::uuid().unwrap()));
        let (dir, target) = (temp.join("clone"), temp.join("target"));
        fs::create_dir_all(&dir).unwrap();
        fs::create_dir(&target).unwrap();
        fs::write(dir.join("main.rs"), "input").unwrap();
        git(&dir, &["init", "-q"]).unwrap();
        git(&dir, &["add", "main.rs"]).unwrap();
        let cargo = CargoInputs { target: target.display().to_string(), copies: Vec::new() };
        let source = dir.join("main.rs");
        let refreshed = |expect: &str| {
            fs::File::open(&source).unwrap().set_modified(UNIX_EPOCH).unwrap();
            warm_inputs(&dir, expect, &cargo).unwrap();
            fs::metadata(&source).unwrap().modified().unwrap() != UNIX_EPOCH
        };

        assert!(refreshed("a"));
        assert!(!refreshed("a"));
        assert!(refreshed("b"));
        fs::remove_dir_all(temp).unwrap();
    }
}

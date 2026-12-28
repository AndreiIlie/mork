//! The merge train's work in a disposable clone of a card's own (fac-68), inside its wall: the candidate is made
//! from the mirror's commits, never touching the card's branch; each run writes what the engine reads into `io/`.

use std::ffi::OsStr;
use std::io::{Read, Seek, SeekFrom};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::process::ExitStatusExt;
use std::path::Path;
use std::process::{Command, ExitStatus, Stdio};

use mork_types::config::Checks;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::container_work::{changed, settled};
use super::work::{BundleIn, NO_HOOKS, Order, WorkError, dirty_paths, git_bytes, io_err, sh, write};

/// A final run's checks. A plain command shares no field with the older form, so a binary that knows only that one, as a
/// container kept since then may hold, refuses the order and never runs the command with arguments added.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum FinalChecks {
    /// Run with `--base` and `--json`, for its report.
    Legacy { command: String, base: String },
    /// Run exactly as written. `disposable`: the clone is the run's own, and what the command leaves there is removed.
    Plain { plain: String, disposable: bool },
}

impl FinalChecks {
    pub fn command(&self) -> &str {
        match self {
            Self::Legacy { command, .. } | Self::Plain { plain: command, .. } => command,
        }
    }

    pub fn of(checks: &Checks, base: &str, disposable: bool) -> Self {
        match checks {
            Checks::Plain(command) => Self::Plain { plain: command.clone(), disposable },
            Checks::Legacy { command, .. } => Self::Legacy { command: command.clone(), base: base.to_owned() },
        }
    }
}

// How a run's checks ended.
#[derive(Default)]
struct Checked {
    ran: bool,
    exit: Option<i32>,
    signal: Option<i32>,
    output: String,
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
    let Order::Candidate { head: h, on, pushed, branch, base, exclude, tracked, local_base } = order else {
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
    // As in an ordinary clone, `origin/<base>` is what the branch is read against; no remote is set for it.
    for name in tracked {
        git(dir, &["update-ref", &format!("refs/remotes/origin/{name}"), &on.into])?;
    }
    super::work::local_base(dir, local_base.as_deref(), branch)?;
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
    write(io, "made.json", &json!({"conflicts": [], "onto_pushed": last.is_some(), "commit": made, "tree": tree}))
}

fn checkout(dir: &Path) -> Result<Value, WorkError> {
    let tracked = porcelain(dir, "--untracked-files=no")?.is_empty();
    let dirty = porcelain(dir, "--untracked-files=all")?;
    let tree = git(dir, &["rev-parse", "HEAD^{tree}"]).ok();
    let named: Vec<&String> = dirty.iter().take(20).collect();
    Ok(json!({"head": head(dir), "tree": tree, "tracked_clean": tracked, "clean": dirty.is_empty(), "dirty": named}))
}

// Its whole output goes to `io/suite.out`; the result keeps its tail, as a review card's suite's.
fn suite(dir: &Path, io: &Path, test: &str) -> Result<(Option<i32>, String), WorkError> {
    logged(dir, io, "suite.out", test).map(|(status, tail)| (status.code(), tail))
}

// Exactly the command, its whole output in `log` under `io`: how it ended, and the output's tail.
fn logged(dir: &Path, io: &Path, log: &'static str, command: &str) -> Result<(ExitStatus, String), WorkError> {
    let path = io.join(log);
    // Made anew, never the install's truncated: the engine reads the suite's as it grows (fac-697).
    match std::fs::remove_file(&path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(io_err(log)(e)),
        _ => {}
    }
    let out = std::fs::File::create(&path).map_err(io_err(log))?;
    let err = out.try_clone().map_err(io_err(log))?;
    let status = Command::new("sh")
        .args(["-c", command])
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(out)
        .stderr(err)
        .status()
        .map_err(io_err("sh"))?;
    Ok((status, tail(io, log)))
}

// The most of the output's end the tail is read from: the whole of a noisy run is never held (fac-970).
const TAIL_WINDOW: u64 = 256 * 1024;

// The last 60 lines of `log` under `io`, the first of them cut where the window starts inside it.
fn tail(io: &Path, log: &str) -> String {
    let read = || -> std::io::Result<Vec<u8>> {
        let mut file = crate::files::regular_file_beneath(io, Path::new(log))?;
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

// The install's failure, if it failed. In a `kept` clone, one that a seat goes on with, it fails too when it changes what
// Git doesn't ignore.
fn install_failure(dir: &Path, io: &Path, install: &str, kept: bool) -> Result<Option<Value>, WorkError> {
    if !kept {
        let (code, words) = suite(dir, io, install)?;
        return Ok((code != Some(0)).then(|| json!({"exit": code, "output": words})));
    }
    let before = settled(dir)?;
    let (code, words) = suite(dir, io, install)?;
    let changed = changed(&before, &settled(dir)?);
    let failed = code != Some(0) || changed.is_some();
    Ok(failed.then(|| json!({"exit": code, "output": words, "changed": changed, "command": install})))
}

fn run_checks(dir: &Path, io: &Path, checks: &FinalChecks) -> Result<Checked, WorkError> {
    match checks {
        FinalChecks::Legacy { command, base } => {
            let json_out = io.join("final-checks.json").display().to_string();
            let (code, output) = sh(dir, command, &["--base", base, "--json", &json_out]);
            Ok(Checked { ran: true, exit: Some(code), signal: None, output })
        }
        FinalChecks::Plain { plain, disposable } => {
            let (status, output) = logged(dir, io, "checks.out", plain)?;
            // The suite that may follow in this clone runs only on a clean one.
            if *disposable {
                git(dir, &["clean", "-q", "-ffd"])?;
            }
            Ok(Checked { ran: true, exit: status.code(), signal: status.signal(), output })
        }
    }
}

/// Runs the install, checks and suite only on the expected clean candidate, recording its state before and after. `kept`
/// says that its clone is a container's builder's own.
pub(super) fn final_run(dir: &Path, io: &Path, order: &Order, kept: bool) -> Result<(), WorkError> {
    let Order::Final { expect, install, checks, test, cargo, restore } = order else {
        return Err(WorkError::Order("not a train's run".into()));
    };
    let before = checkout(dir)?;
    let ready = before["head"].as_str() == Some(expect.as_str()) && before["clean"].as_bool() == Some(true);
    if let Some(cargo) = cargo.as_ref().filter(|_| ready) {
        warm_inputs(dir, expect, cargo)?;
    }
    let (mut checked, mut ran, mut exit, mut output) = (Checked::default(), false, None, String::new());
    // The project's install first, in a clone just made: its failure is told as its own, no suite having run.
    if let Some(i) = install.as_deref().filter(|_| ready) {
        let i = restore.as_ref().map_or(i, |r| super::restore::command(dir, i, r));
        if let Some(failure) = install_failure(dir, io, i, kept)? {
            let j = json!({"before": before, "after": checkout(dir)?, "checks_exit": null, "ran": false,
                           "exit": null, "output": "", "install": failure});
            return write(io, "final.json", &j);
        }
    }
    if ready {
        if let Some(k) = checks {
            checked = run_checks(dir, io, k)?;
        }
        if let Some(t) = test {
            (exit, output) = suite(dir, io, t)?;
            ran = true;
        }
    }
    let after = checkout(dir)?;
    let j = json!({"before": before, "after": after, "checks_ran": checked.ran, "checks_exit": checked.exit,
                   "checks_signal": checked.signal, "checks_output": checked.output, "ran": ran, "exit": exit,
                   "output": output});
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

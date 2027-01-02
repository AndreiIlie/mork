//! The merge train's work in a disposable clone of a card's own (fac-68), inside a container: the candidate is made
//! from the mirror's commits, never touching the card's branch; each run writes what the engine reads into `io/`.

use std::io::{Read, Seek, SeekFrom};
use std::os::unix::process::ExitStatusExt;
use std::path::Path;
use std::process::{Command, ExitStatus, Stdio};

use mork_types::config::Checks;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::container_work::{LOG, REPORT};
use super::work::{BundleIn, Order, WorkError, dirty_paths, io_err, write};

/// A final run's checks. `disposable` is set when the clone is the run's own: what the command leaves there is removed.
// A plain command has no `command` of the older form, so a binary that knows only that one, as a container kept since
// then may hold, refuses the order and never runs the command with arguments added.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum FinalChecks {
    /// Run with `--base` and `--json`, for its report.
    Legacy {
        command: String,
        base: String,
        #[serde(default)]
        disposable: bool,
    },
    /// Run exactly as written, always in a disposable clone; the field stays for a container whose binary reads it.
    Plain { plain: String, disposable: bool },
}

impl FinalChecks {
    pub fn command(&self) -> &str {
        match self {
            Self::Legacy { command, .. } | Self::Plain { plain: command, .. } => command,
        }
    }

    /// The project's checks against `base`. `disposable` is the older form's: a standalone review reads what it left.
    pub fn of(checks: &Checks, base: &str, disposable: bool) -> Self {
        match checks {
            Checks::Plain(command) => Self::Plain { plain: command.clone(), disposable: true },
            Checks::Legacy { command, .. } => {
                Self::Legacy { command: command.clone(), base: base.to_owned(), disposable }
            }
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
    let Order::Candidate { head: h, on, pushed, branch, base, tracked, local_base } = order else {
        return Err(WorkError::Order("not a candidate".into()));
    };
    git(dir, &["init", "-q"])?;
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
    let changed = porcelain(dir, "--untracked-files=no")?;
    let clean = porcelain(dir, "--untracked-files=all")?.is_empty();
    let tree = git(dir, &["rev-parse", "HEAD^{tree}"]).ok();
    let named: Vec<&String> = changed.iter().take(20).collect();
    Ok(json!({"head": head(dir), "tree": tree, "tracked_clean": changed.is_empty(), "clean": clean, "changed": named}))
}

// Exactly the script, `$@` its arguments, its whole output in the run's log under `io`: how it ended, and the output's
// tail.
fn logged(dir: &Path, io: &Path, script: &str, args: &[&str]) -> Result<(ExitStatus, String), WorkError> {
    let path = io.join(LOG);
    // Made anew, never an earlier command's truncated: the engine reads the suite's as it grows (fac-697).
    match std::fs::remove_file(&path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(io_err(LOG)(e)),
        _ => {}
    }
    let out = std::fs::File::create(&path).map_err(io_err(LOG))?;
    let err = out.try_clone().map_err(io_err(LOG))?;
    let status = Command::new("sh")
        .args(["-c", script, "sh"])
        .args(args)
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(out)
        .stderr(err)
        .status()
        .map_err(io_err("sh"))?;
    Ok((status, tail(io)))
}

// The most of the output's end the tail is read from: the whole of a noisy run is never held (fac-970).
const TAIL_WINDOW: u64 = 256 * 1024;

// The last 60 lines of the run's log under `io`, the first of them cut where the window starts inside it.
fn tail(io: &Path) -> String {
    let read = || -> std::io::Result<Vec<u8>> {
        let mut file = crate::files::regular_file_beneath(io, Path::new(LOG))?;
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

fn install_failure(dir: &Path, io: &Path, install: &str) -> Result<Option<Value>, WorkError> {
    let (status, output) = logged(dir, io, install, &[])?;
    Ok((!status.success()).then(|| json!({"exit": status.code(), "output": output})))
}

fn run_checks(dir: &Path, io: &Path, checks: &FinalChecks) -> Result<Checked, WorkError> {
    let ((status, output), disposable) = match checks {
        FinalChecks::Legacy { command, base, disposable } => {
            let report = io.join(REPORT).display().to_string();
            (logged(dir, io, &format!("{command} \"$@\""), &["--base", base, "--json", &report])?, *disposable)
        }
        FinalChecks::Plain { plain, disposable } => (logged(dir, io, plain, &[])?, *disposable),
    };
    // The suite that may follow in this clone runs only on a clean one.
    if disposable {
        git(dir, &["clean", "-q", "-ffd"])?;
    }
    Ok(Checked { ran: true, exit: status.code(), signal: status.signal(), output })
}

/// Runs the install, checks and suite only on the expected clean candidate, recording its state before and after.
pub(super) fn final_run(dir: &Path, io: &Path, order: &Order) -> Result<(), WorkError> {
    let Order::Final { expect, install, checks, test } = order else {
        return Err(WorkError::Order("not a train's run".into()));
    };
    let before = checkout(dir)?;
    let ready = before["head"].as_str() == Some(expect.as_str()) && before["clean"].as_bool() == Some(true);
    let (mut checked, mut ran, mut exit, mut output) = (Checked::default(), false, None, String::new());
    // The project's install first, in a clone just made: its failure is told as its own, no suite having run.
    if let Some(i) = install.as_deref().filter(|_| ready)
        && let Some(failure) = install_failure(dir, io, i)?
    {
        let j = json!({"before": before, "after": checkout(dir)?, "checks_exit": null, "ran": false,
                       "exit": null, "output": "", "install": failure});
        return write(io, "final.json", &j);
    }
    if ready {
        if let Some(k) = checks {
            checked = run_checks(dir, io, k)?;
        }
        if let Some(t) = test {
            let (status, tail) = logged(dir, io, t, &[])?;
            (ran, exit, output) = (true, status.code(), tail);
        }
    }
    let after = checkout(dir)?;
    let j = json!({"before": before, "after": after, "checks_ran": checked.ran, "checks_exit": checked.exit,
                   "checks_signal": checked.signal, "checks_output": checked.output, "ran": ran, "exit": exit,
                   "output": output});
    write(io, "final.json", &j)
}

//! What `mork container-work` shares with the runs that `runner` makes in its clones: their orders, and Git on a clone.
//! Each writes what the engine reads into the job's `io/`.

use std::path::Path;
use std::process::Command;

use serde::{Deserialize, Serialize};
use serde_json::json;

/// A bundle and the ref it holds, fetched into `into`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BundleIn {
    pub bundle: String,
    pub r#ref: String,
    pub into: String,
}

/// Inputs for projecting a preceding review candidate onto the current round's base (fac-628).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RebasePrevious {
    pub prev_base: String,
    pub prev_ref: String,
    pub new_base: String,
    pub into: String,
}

/// The file of a job's `io/` that says what became of that projection.
pub const REBASED: &str = "rebased.json";

/// What a run in a clone of the queue's does.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "work", rename_all = "kebab-case")]
pub enum Order {
    /// A merge train's candidate made in an empty folder of its own (fac-68): the head, on the
    /// commit pushed last when there is one, with `on` merged in.
    Candidate {
        head: BundleIn,
        on: BundleIn,
        pushed: Option<BundleIn>,
        branch: String,
        base: String,
        /// The branches whose `origin/<name>` is `on`: the base, and a PR's destination when it is another.
        #[serde(default)]
        tracked: Vec<String>,
        #[serde(default)]
        local_base: Option<String>,
    },
    /// The merge train's run in a candidate's clone (fac-10, fac-68): the install, the checks, the
    /// suite.
    Final { expect: String, install: Option<String>, checks: Option<super::runner::FinalChecks>, test: Option<String> },
}

/// What stopped a work order (1.12.4).
#[derive(Debug)]
pub enum WorkError {
    /// git couldn't run.
    Run(std::io::Error),
    /// git refused: the command and its words.
    Git { args: String, stderr: String },
    /// A file of the order or of `io/`: which, and the error.
    Io { what: String, source: std::io::Error },
    /// The order, or a file the work wrote, isn't the JSON it should be.
    Json { what: String, source: serde_json::Error },
    /// The order can't run as it was given.
    Order(String),
}

impl std::fmt::Display for WorkError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Run(e) => write!(f, "git: {e}"),
            Self::Git { args, stderr } => write!(f, "git {args}: {stderr}"),
            Self::Io { what, source } => write!(f, "{what}: {source}"),
            Self::Json { what, source } => write!(f, "{what}: {source}"),
            Self::Order(why) => f.write_str(why),
        }
    }
}

impl std::error::Error for WorkError {}

pub(super) fn io_err(what: impl Into<String>) -> impl FnOnce(std::io::Error) -> WorkError {
    let what = what.into();
    move |source| WorkError::Io { what, source }
}

pub(crate) const NO_HOOKS: [&str; 4] = ["-c", "core.hooksPath=/dev/null", "-c", "core.fsmonitor=false"];

pub(super) fn git(dir: &Path, args: &[&str]) -> Result<String, WorkError> {
    git_bytes(dir, args).map(|out| String::from_utf8_lossy(&out).trim_end().to_owned())
}

pub(super) fn git_bytes(dir: &Path, args: &[&str]) -> Result<Vec<u8>, WorkError> {
    let out = Command::new("git").args(args).current_dir(dir).output().map_err(WorkError::Run)?;
    if out.status.success() {
        Ok(out.stdout)
    } else {
        Err(WorkError::Git { args: args.join(" "), stderr: String::from_utf8_lossy(&out.stderr).trim().to_owned() })
    }
}

pub(super) fn git_no_hooks(dir: &Path, args: &[&str]) -> Result<String, WorkError> {
    let mut all = NO_HOOKS.to_vec();
    all.extend_from_slice(args);
    git(dir, &all)
}

pub(super) fn write(io: &Path, name: &str, v: &serde_json::Value) -> Result<(), WorkError> {
    std::fs::write(io.join(name), v.to_string()).map_err(io_err(name))
}

pub(super) fn fetch_in(dir: &Path, b: &BundleIn) -> Result<(), WorkError> {
    let spec = format!("+{}:{}", b.r#ref, b.into);
    git(dir, &["fetch", "-q", "--no-tags", &b.bundle, &spec]).map(|_| ())
}

// Where a base's tip lands before origin/<base> moves to it.
const BASE_IN: &str = "refs/mork/base-in";

// origin/<base> moves to the tip brought in, never back from a newer one a refresh brought (fac-333).
pub(super) fn fetch_forward(dir: &Path, b: &BundleIn) -> Result<(), WorkError> {
    fetch_in(dir, &BundleIn { into: BASE_IN.into(), ..b.clone() })?;
    if git(dir, &["merge-base", "--is-ancestor", BASE_IN, &b.into]).is_err() {
        git(dir, &["update-ref", &b.into, BASE_IN])?;
    }
    git(dir, &["update-ref", "-d", BASE_IN]).map(|_| ())
}

/// Projects a preceding round onto the moved base, and what came of it; none when Git couldn't. It runs in the clone's
/// own container, never in the shared mirror (fac-628).
pub(super) fn project_previous(dir: &Path, rp: &RebasePrevious) -> Option<serde_json::Value> {
    let mb = format!("--merge-base={}", rp.prev_base);
    let out = Command::new("git")
        .args(NO_HOOKS)
        .args(["merge-tree", "--write-tree", "--name-only", "--no-messages", "-z", &mb, &rp.prev_ref, &rp.new_base])
        .current_dir(dir)
        .output()
        .ok()?;
    let conflicted = match out.status.code() {
        Some(0) => false,
        Some(1) => true,
        _ => return None,
    };
    let (tree, conflicts) = crate::git::parse_merge_tree(std::str::from_utf8(&out.stdout).ok()?, conflicted)?;
    let commit_args = [
        "-c",
        "user.name=review",
        "-c",
        "user.email=review@local",
        "commit-tree",
        &tree,
        "-p",
        &rp.prev_ref,
        "-p",
        &rp.new_base,
        "-m",
        "Previous round on current base",
    ];
    let commit = git_no_hooks(dir, &commit_args).ok()?;
    git_no_hooks(dir, &["update-ref", &rp.into, &commit]).ok()?;
    let merged_only = merged_only(dir, &rp.prev_ref, &commit, &conflicts);
    Some(json!({"status": "projected", "conflicted": conflicted, "conflicts": conflicts, "merged_only": merged_only}))
}

// The files that only the merge of the base changed: none when either diff fails. Conflicts are dropped by name, as Git keeps
// the changed side of a modify/delete one whole, with no markers: resolved to that side, it shows in the first diff alone.
fn merged_only(dir: &Path, prev_ref: &str, projected: &str, conflicts: &[String]) -> Vec<String> {
    let names = |from: &str, to: &str| {
        let out = git_no_hooks(dir, &["diff", "--no-renames", "--name-only", "-z", from, to]).ok()?;
        Some(out.split('\0').filter(|p| !p.is_empty()).map(str::to_owned).collect::<std::collections::BTreeSet<_>>())
    };
    let (Some(merged), Some(since)) = (names(prev_ref, projected), names(projected, "HEAD")) else { return Vec::new() };
    merged.difference(&since).filter(|path| !conflicts.contains(path)).cloned().collect()
}

// The local base on `origin/<base>`, for `git log <base>..HEAD` to read as the gate does (fac-165):
// never the branch checked out, never in a clone with no `origin/<base>`.
pub(super) fn local_base(dir: &Path, base: Option<&str>, branch: &str) -> Result<(), WorkError> {
    let Some(base) = base.filter(|b| *b != branch) else { return Ok(()) };
    let tracked = format!("refs/remotes/origin/{base}");
    if git(dir, &["rev-parse", "--verify", "-q", &tracked]).is_err() {
        return Ok(());
    }
    git(dir, &["update-ref", &format!("refs/heads/{base}"), &tracked]).map(|_| ())
}

pub(super) fn dirty_paths(z: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut parts = z.split('\0').filter(|p| !p.is_empty());
    while let Some(entry) = parts.next() {
        let (xy, path) = (entry.get(..2).unwrap_or(""), entry.get(3..).unwrap_or(""));
        out.push(path.to_owned());
        if (xy.starts_with('R') || xy.starts_with('C'))
            && let Some(src) = parts.next()
        {
            out.push(src.to_owned());
        }
    }
    out
}

pub(super) fn sh(dir: &Path, cmd: &str, args: &[&str]) -> (i32, String) {
    let script = format!("{cmd} \"$@\"");
    let mut argv = vec!["-c", script.as_str(), "sh"];
    argv.extend_from_slice(args);
    match Command::new("sh").args(&argv).current_dir(dir).output() {
        Ok(o) => {
            let mut words = String::from_utf8_lossy(&o.stdout).into_owned();
            words.push_str(&String::from_utf8_lossy(&o.stderr));
            let tail: Vec<&str> = words.lines().rev().take(20).collect();
            (o.status.code().unwrap_or(-1), tail.into_iter().rev().collect::<Vec<_>>().join("\n"))
        }
        Err(e) => (-1, e.to_string()),
    }
}

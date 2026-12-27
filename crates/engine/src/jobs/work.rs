//! `mork work <order.json>`: the git of a clone, run inside its wall (1.2.4, 4.2); the merge train's work in a
//! clone of its own is `runner`'s (fac-68). Each writes what the engine reads into the job's `io/`.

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

/// What a work job does.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "work", rename_all = "kebab-case")]
pub enum Order {
    /// Clones a bundle on the branch at `start`, excluding copied project files from commits.
    /// With `base`, integrates its tip first; continued runs start at their own head (fac-111).
    Clone {
        from: BundleIn,
        branch: String,
        start: String,
        exclude: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        base: Option<BundleIn>,
        /// The base's name, its local branch set to `origin/<base>` (fac-165).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        local_base: Option<String>,
        /// A review round's previous candidate, kept reachable as `refs/rounds/<n>` (fac-251).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        previous: Option<BundleIn>,
        /// Rare base commits not reachable from `from` or `previous`, fetched then unref'd (fac-628).
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        extra: Vec<BundleIn>,
        /// Projects `previous` onto the moved base as `refs/rounds/<n>-on-base` (fac-628).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rebase_previous: Option<RebasePrevious>,
    },
    /// The clone's status, its commits past `base_tip` bundled out, and the base in first; with
    /// `fork_in`, a fork point the clone lacked, in before the base (fac-12).
    Bundle {
        base_tip: String,
        base_in: Option<BundleIn>,
        diff: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fork_in: Option<BundleIn>,
        /// The base's name, its local branch moved with `origin/<base>` (fac-165).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        local_base: Option<String>,
        /// A refresh's: the base in and the status written, no commits bundled out (fac-333).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        base_only: bool,
    },
    /// A merge train's candidate made in an empty folder of its own (fac-68): the head, on the
    /// commit pushed last when there is one, with `on` merged in.
    Candidate {
        head: BundleIn,
        on: BundleIn,
        pushed: Option<BundleIn>,
        branch: String,
        base: String,
        exclude: Vec<String>,
        /// The branches whose `origin/<name>` is `on`: the base, and a PR's destination when it is another.
        #[serde(default)]
        tracked: Vec<String>,
        #[serde(default)]
        local_base: Option<String>,
    },
    /// The merge train's run in a candidate's clone (fac-10, fac-68): the install, the checks, the
    /// suite.
    Final {
        expect: String,
        install: Option<String>,
        checks: Option<super::runner::FinalChecks>,
        test: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cargo: Option<super::runner::CargoInputs>,
        /// The snapshot copied in place of the install (fac-986); none, or one that can't be used, runs `install`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        restore: Option<super::restore::Restore>,
    },
    /// A clone's install on a project with snapshots (fac-986): `restore`, or `install` when it can't be used.
    Install { install: String, restore: super::restore::Restore },
    /// Makes a pilot card's Docker Sandbox `name` from a repository of its own at `source`, outside every wall.
    SandboxCreate {
        home: String,
        name: String,
        source: String,
        cpus: u32,
        memory: String,
        branch: String,
        start: BundleIn,
        base: String,
        tip: Option<BundleIn>,
    },
    /// Compares that sandbox with what was saved of it and keeps it up; `fresh`, it was never started.
    /// Its key isn't in the order: the job reads it from the state.
    SandboxStart { home: String, card: String, fresh: Option<super::sandbox::CloneSetup>, skills: Option<String> },
    /// Reads the sandbox's clone as `Bundle` reads a card's: its status, and its commits past `past`.
    SandboxBundle { home: String, card: String, past: String },
}

/// What stopped a work order, printed by `mork work` (1.12.4).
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

/// Runs the order at `order_path`; the folder it works in is the current one.
pub fn run(order_path: &Path) -> Result<i32, WorkError> {
    let text = std::fs::read_to_string(order_path).map_err(io_err(order_path.display().to_string()))?;
    let order: Order =
        serde_json::from_str(&text).map_err(|source| WorkError::Json { what: "the order".into(), source })?;
    let io = order_path.parent().map(Path::to_path_buf).unwrap_or_default();
    let here = std::env::current_dir().map_err(io_err("the working folder"))?;
    match order {
        Order::Clone { from, branch, start, exclude, base, local_base, previous, extra, rebase_previous } => {
            let ins: Vec<&BundleIn> = base.iter().chain(previous.iter()).chain(extra.iter()).chain([&from]).collect();
            let at = Start { branch: &branch, start: &start, local_base: local_base.as_deref() };
            clone(&here, &io, &ins, &at, &exclude, &extra, rebase_previous.as_ref())
        }
        Order::Bundle { base_tip, base_in, diff, fork_in, local_base, base_only } => {
            if let Some(f) = &fork_in {
                fetch_in(&here, f)?;
            }
            if let Some(b) = &base_in {
                fetch_forward(&here, b)?;
            }
            bundle(&here, &io, &base_tip, diff, local_base.as_deref(), !base_only)
        }
        Order::Candidate { .. } => super::runner::candidate(&here, &io, &order),
        Order::Final { .. } => super::runner::final_run(&here, &io, &order, false),
        Order::Install { install, restore } => return super::restore::install(&here, &install, &restore),
        Order::SandboxCreate { .. } | Order::SandboxStart { .. } | Order::SandboxBundle { .. } => sandbox(&io, &order),
    }
    .map(|()| 0)
}

fn sandbox(io: &Path, order: &Order) -> Result<(), WorkError> {
    use super::sandbox::{Limits, Owned, Sbx, Source};
    let found = match order {
        Order::SandboxCreate { home, name, source, cpus, memory, branch, start, base, tip } => {
            let from = Source { branch, start, base, tip: tip.as_ref() };
            let own = Owned { name, source, id: None };
            Sbx { home: Path::new(home) }.create(own, &from, &Limits { cpus: *cpus, memory })
        }
        Order::SandboxStart { home, card, fresh, skills } => {
            start_sandbox(Path::new(home), card, fresh.as_ref(), skills.as_deref().map(Path::new))
        }
        Order::SandboxBundle { home, card, past } => {
            let home = Path::new(home);
            let read = saved_sandbox(home, card).and_then(|(_, vm)| Sbx { home }.capture(Owned::of(&vm), past, io));
            return write(io, "status.json", &read.map_err(WorkError::Order)?);
        }
        _ => Err("not a sandbox's order".into()),
    };
    write(io, "sandbox.json", &found.map_err(WorkError::Order)?)
}

fn saved_sandbox(home: &Path, card: &str) -> Result<(u16, mork_types::sandbox::Vm), String> {
    let state = crate::paths::Home::new(home).state_db();
    let saved = crate::store::Store::open_read_only(&state).and_then(|s| s.sandbox(card)).map_err(|e| e.to_string())?;
    saved.and_then(|s| Some((s.port, s.vm?))).ok_or_else(|| format!("{card} has no sandbox"))
}

fn start_sandbox(
    home: &Path,
    card: &str,
    fresh: Option<&super::sandbox::CloneSetup>,
    skills: Option<&Path>,
) -> Result<serde_json::Value, String> {
    use super::sandbox::{Fresh, Owned, Relay, Sbx};
    let (port, vm) = saved_sandbox(home, card)?;
    let bin = std::env::current_exe().map_err(|e| format!("Mork's own binary: {e}"))?;
    let fresh = fresh.map(|clone| Fresh { relay: Relay { bin: &bin, port, key: &vm.key }, clone });
    Sbx { home }.start(Owned::of(&vm), fresh.as_ref(), skills)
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

struct Start<'a> {
    branch: &'a str,
    start: &'a str,
    local_base: Option<&'a str>,
}

fn clone(
    dir: &Path,
    io: &Path,
    ins: &[&BundleIn],
    at: &Start<'_>,
    exclude: &[String],
    extra: &[BundleIn],
    rebase: Option<&RebasePrevious>,
) -> Result<(), WorkError> {
    let (branch, start) = (at.branch, at.start);
    git(dir, &["init", "-q"])?;
    if !exclude.is_empty() {
        let lines: String = exclude.iter().map(|f| format!("/{}\n", f.trim_start_matches('/'))).collect();
        std::fs::write(dir.join(".git/info/exclude"), lines).map_err(io_err("info/exclude"))?;
    }
    for b in ins {
        fetch_in(dir, b)?;
    }
    git(dir, &["checkout", "-q", "-b", branch, start])?;
    local_base(dir, at.local_base, branch)?;
    if let Some(rebased) = rebase.and_then(|rp| project_previous(dir, rp)) {
        write(io, REBASED, &rebased)?;
    }
    // Keep fetched base objects resolvable by SHA without leaving temporary refs behind (fac-628).
    for b in extra {
        let _ = git_no_hooks(dir, &["update-ref", "-d", &b.into]);
    }
    status(dir, io, start, false).map(|_| ())
}

/// Projects a preceding round onto the moved base, and what came of it; none when Git couldn't. It runs in the clone's
/// own wall or container, never in the shared mirror (fac-628).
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

// The files the merge of the base changed that the card's own changes since the round leave alone: none when
// either diff fails, so no file is wrongly labelled. Conflicts are excluded even if the resolution matches the projection.
fn merged_only(dir: &Path, prev_ref: &str, projected: &str, conflicts: &[String]) -> Vec<String> {
    let names = |from: &str, to: &str| {
        let out = git_no_hooks(dir, &["diff", "--no-renames", "--name-only", "-z", from, to]).ok()?;
        Some(out.split('\0').filter(|p| !p.is_empty()).map(str::to_owned).collect::<std::collections::BTreeSet<_>>())
    };
    let (Some(merged), Some(since)) = (names(prev_ref, projected), names(projected, "HEAD")) else { return Vec::new() };
    merged.difference(&since).filter(|path| !conflicts.contains(path)).cloned().collect()
}

fn status(dir: &Path, io: &Path, base_tip: &str, diff: bool) -> Result<(String, Option<String>, usize), WorkError> {
    let branch = git(dir, &["symbolic-ref", "-q", "--short", "HEAD"]).unwrap_or_default();
    let head = git(dir, &["rev-parse", "--verify", "-q", "HEAD"]).ok().filter(|h| h.len() == 40);
    let porcelain = git(dir, &["status", "--porcelain=v1", "-z", "--untracked-files=all"])?;
    let dirty = dirty_paths(&porcelain);
    let ahead = match &head {
        Some(h) if h != base_tip => {
            let range = format!("{base_tip}..{h}");
            git(dir, &["rev-list", "--count", &range]).ok().and_then(|n| n.trim().parse().ok()).unwrap_or(1)
        }
        _ => 0,
    };
    if diff {
        let d = git(dir, &["diff", "--no-color", base_tip]).unwrap_or_default();
        std::fs::write(io.join("diff"), d).map_err(io_err("diff"))?;
    }
    let st = json!({"branch": branch, "head": head, "clean": dirty.is_empty(), "dirty": dirty, "bundle": false});
    write(io, "status.json", &st)?;
    Ok((branch, head, ahead))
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

fn bundle(dir: &Path, io: &Path, base_tip: &str, diff: bool, base: Option<&str>, out: bool) -> Result<(), WorkError> {
    let (branch, head, ahead) = status(dir, io, base_tip, diff)?;
    local_base(dir, base, &branch)?;
    let Some(head) = head.filter(|_| out && ahead > 0) else { return Ok(()) };
    let out = io.join("out.bundle").display().to_string();
    let tip = if branch.is_empty() { "HEAD".to_owned() } else { branch };
    let not = format!("^{base_tip}");
    git(dir, &["bundle", "create", "-q", &out, &tip, &not])?;
    let mut st: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(io.join("status.json")).map_err(io_err("status.json"))?)
            .map_err(|source| WorkError::Json { what: "status.json".into(), source })?;
    st["bundle"] = json!(true);
    st["head"] = json!(head);
    write(io, "status.json", &st)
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

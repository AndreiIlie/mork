//! `mork container-work <job>`: Mork's own work in a seat's container, by the order the container was handed. Git runs on
//! the seat's clone only there. What the work makes leaves on its output: one line of JSON, then the files it names.

use std::io::{self, Write};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::sandbox_work::{KEEP, KEEP_AS};
use super::work::{BundleIn, WorkError, dirty_paths, fetch_forward, fetch_in, git, git_no_hooks, io_err, local_base};
use crate::files;

/// The file of a handed folder that holds its order.
pub const ORDER: &str = "order.json";
/// The commits taken out of a clone, and the one ref their bundle holds.
pub const OUT: &str = "out.bundle";
pub const OUT_REF: &str = "refs/mork/out";
/// What a removed container's clone still held.
pub const KEPT: &str = "kept.tar";
// In a clone's `.git`: Mork made it. A clone is ordered only while its seat never used one, so such a one is made again.
const MADE: &str = "mork/clone";
// How often a clone may move under its reader before the reader gives up.
const MOVES: usize = 5;
// The most paths a status names: the rest are only counted.
const PATHS: usize = 200;

/// What the container is asked for, on the clone at `dir`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Order {
    pub dir: String,
    pub work: Work,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Work {
    Clone(Fresh),
    /// Brings each commit in under its ref; no file or branch of the seat's moves.
    Give(Vec<BundleIn>),
    Read(Read),
    /// Packs the handoff, the commits that hold none of `known` and the uncommitted changes.
    Keep {
        known: Vec<String>,
    },
}

/// A clone made in the project's folder of the image, whose ignored files stay.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Fresh {
    pub start: BundleIn,
    /// The branch it stands on, or none for a detached head.
    pub branch: Option<String>,
    pub base: Option<BundleIn>,
    pub local_base: Option<String>,
    /// The name and email address its commits are made under.
    pub author: (String, String),
}

/// A clone's status, with its commits past `past` bundled when it is named.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Read {
    pub past: Option<String>,
    pub fork_in: Option<BundleIn>,
    pub base_in: Option<BundleIn>,
    pub local_base: Option<String>,
}

/// The first line of the output: what was found, and the name and length of each file after it.
#[derive(Debug, Serialize, Deserialize)]
pub struct Header {
    pub status: Value,
    pub files: Vec<(String, u64)>,
}

pub fn main(args: &[String]) -> i32 {
    let [job] = args else {
        eprintln!("usage: mork container-work <job>");
        return 2;
    };
    match done(&super::mini::handed_work(job)) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}

// A status, and the one file that leaves with it, by its name.
type Outcome = (Value, Option<(&'static str, PathBuf)>);

// Removed with what it holds once its result has left.
struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn done(handed: &Path) -> Result<(), WorkError> {
    let order: Order = files::read_json(&handed.join(ORDER))
        .map_err(io_err("the order"))?
        .ok_or_else(|| WorkError::Order("the container was handed no order".into()))?;
    let dir = Path::new(&order.dir);
    let scratch = Scratch(std::env::temp_dir().join(format!("mork-work-{}", mork_sys::getpid())));
    std::fs::create_dir_all(&scratch.0).map_err(io_err(scratch.0.display().to_string()))?;
    let handed = |b: &BundleIn| BundleIn { bundle: handed.join(&b.bundle).display().to_string(), ..b.clone() };
    let outcome = match &order.work {
        Work::Clone(f) => (clone(dir, f, &handed)?, None),
        Work::Give(ins) => {
            ins.iter().try_for_each(|b| fetch_in(dir, &handed(b)))?;
            (json!({}), None)
        }
        Work::Read(r) => read(dir, r, &handed, &scratch.0.join(OUT))?,
        Work::Keep { known } => (json!({}), Some((KEPT, kept(dir, known, &scratch.0.join(KEPT))?))),
    };
    sent(outcome)
}

fn sent((status, file): Outcome) -> Result<(), WorkError> {
    let opened = file.map(|(name, path)| {
        let f = std::fs::File::open(&path)?;
        let len = f.metadata()?.len();
        Ok::<_, io::Error>((name.to_owned(), len, f))
    });
    let opened = opened.transpose().map_err(io_err("the result"))?;
    let files = opened.iter().map(|(name, len, _)| (name.clone(), *len)).collect();
    let mut line = serde_json::to_vec(&Header { status, files })
        .map_err(|source| WorkError::Json { what: "the result".into(), source })?;
    line.push(b'\n');
    let mut out = io::stdout().lock();
    let mut send = || {
        out.write_all(&line)?;
        if let Some((_, _, f)) = &opened {
            io::copy(&mut &*f, &mut out)?;
        }
        out.flush()
    };
    send().map_err(io_err("the result"))
}

fn runs(program: &str) -> bool {
    let quiet = Command::new(program).arg("--version").stdin(Stdio::null()).output();
    !matches!(quiet, Err(e) if e.kind() == io::ErrorKind::NotFound)
}

fn refused<T>(why: impl Into<String>) -> Result<T, WorkError> {
    Err(WorkError::Order(why.into()))
}

// The folder is the image's, with its dependencies: only a user who owns it can have a clone there.
fn usable(dir: &Path) -> Result<(), WorkError> {
    for program in ["git", "tar"] {
        if !runs(program) {
            return refused(format!("the image has no `{program}`, which a clone in the container needs"));
        }
    }
    let shown = dir.display();
    if !dir.exists() && std::fs::create_dir_all(dir).is_err() {
        return refused(format!("the image has no folder {shown}, and its user can't make it"));
    }
    let owner = |p: &Path| std::fs::metadata(p).map(|m| m.uid()).map_err(io_err(p.display().to_string()));
    if owner(dir)? != owner(Path::new("/proc/self"))? {
        return refused(format!("{shown} doesn't belong to the image's user, who can't write a clone there"));
    }
    Ok(())
}

// A clone cut short, or one whose end was never heard of, goes with the files it checked out.
fn cleared(dir: &Path) -> Result<(), WorkError> {
    let git_dir = dir.join(".git");
    if std::fs::symlink_metadata(&git_dir).is_err() {
        return Ok(());
    }
    if !git_dir.join(MADE).exists() {
        return refused(format!("the image brings a repository of its own at {}: build it without one", dir.display()));
    }
    for path in git(dir, &["ls-files", "-z"]).unwrap_or_default().split('\0').filter(|p| !p.is_empty()) {
        let _ = std::fs::remove_file(dir.join(path));
    }
    std::fs::remove_dir_all(&git_dir).map_err(io_err(git_dir.display().to_string()))
}

fn clone(dir: &Path, f: &Fresh, handed: &impl Fn(&BundleIn) -> BundleIn) -> Result<Value, WorkError> {
    usable(dir)?;
    cleared(dir)?;
    // The image's own templates could bring hooks.
    git(dir, &["init", "-q", "--template="])?;
    let made = dir.join(".git").join(MADE);
    let handoff = dir.join(".git/mork/handoff");
    std::fs::create_dir_all(&handoff).and_then(|()| std::fs::write(&made, b"")).map_err(io_err("the new clone"))?;
    git(dir, &["config", "user.name", &f.author.0])?;
    git(dir, &["config", "user.email", &f.author.1])?;
    for b in f.base.iter().chain([&f.start]) {
        fetch_in(dir, &handed(b))?;
    }
    // The index first: a clone cut short then knows every file it may have written.
    git_no_hooks(dir, &["read-tree", &f.start.into])?;
    let place: Vec<&str> = f.branch.as_deref().map_or(vec!["--detach"], |b| vec!["--no-track", "-B", b]);
    let argv: Vec<&str> = ["checkout", "-q", "-f"].into_iter().chain(place).chain([f.start.into.as_str()]).collect();
    git_no_hooks(dir, &argv)?;
    local_base(dir, f.local_base.as_deref(), f.branch.as_deref().unwrap_or_default())?;
    let left = dirty_paths(&git_no_hooks(dir, &["status", "--porcelain=v1", "-z", "--untracked-files=all"])?);
    if !left.is_empty() {
        let named: Vec<&str> = left.iter().take(10).map(String::as_str).collect();
        return refused(format!(
            "the image has files in {} that the commit neither tracks nor ignores ({} in all): {}. Build the image \
             without them, or have the project ignore them, then start the card again",
            dir.display(),
            left.len(),
            named.join(", ")
        ));
    }
    Ok(json!({}))
}

type Found = (String, Option<String>, Vec<String>);

// The branch, the head and the unclean paths, all of one moment as far as Git can tell; none when the head moved.
fn seen(dir: &Path) -> Result<Option<Found>, WorkError> {
    let head = || git(dir, &["rev-parse", "--verify", "-q", "HEAD"]).ok().filter(|h| matches!(h.len(), 40 | 64));
    let before = head();
    let dirty = dirty_paths(&git_no_hooks(dir, &["status", "--porcelain=v1", "-z", "--untracked-files=all"])?);
    let branch = git(dir, &["symbolic-ref", "-q", "--short", "HEAD"]).unwrap_or_default();
    Ok((head() == before).then_some((branch, before, dirty)))
}

fn read(dir: &Path, r: &Read, handed: &impl Fn(&BundleIn) -> BundleIn, out: &Path) -> Result<Outcome, WorkError> {
    if let Some(b) = &r.fork_in {
        fetch_in(dir, &handed(b))?;
    }
    if let Some(b) = &r.base_in {
        fetch_forward(dir, &handed(b))?;
    }
    for _ in 0..MOVES {
        let Some(found) = seen(dir)? else { continue };
        let (branch, head, dirty) = &found;
        local_base(dir, r.local_base.as_deref(), branch)?;
        let bundled = match (head, &r.past) {
            (Some(h), Some(past)) => bundled(dir, h, past, out)?,
            _ => false,
        };
        // Read once more: what left is what the clone holds still.
        if seen(dir)?.as_ref() != Some(&found) {
            continue;
        }
        let named: Vec<&String> = dirty.iter().take(PATHS).collect();
        let status =
            json!({"branch": branch, "head": head, "clean": dirty.is_empty(), "dirty": named, "bundle": bundled});
        return Ok((status, bundled.then(|| (OUT, out.to_path_buf()))));
    }
    refused(format!(
        "{} changed {MOVES} times while it was read: a script that still runs in the container writes there",
        dir.display()
    ))
}

fn bundled(dir: &Path, head: &str, past: &str, out: &Path) -> Result<bool, WorkError> {
    if head == past {
        return Ok(false);
    }
    let not = format!("^{past}");
    if git(dir, &["rev-list", "--count", head, &not])? == "0" {
        return Ok(false);
    }
    git_no_hooks(dir, &["update-ref", OUT_REF, head])?;
    git_no_hooks(dir, &["bundle", "create", "-q", &out.display().to_string(), OUT_REF, &not])?;
    Ok(true)
}

fn kept(dir: &Path, known: &[String], out: &Path) -> Result<PathBuf, WorkError> {
    let to = std::fs::File::create(out).map_err(io_err(out.display().to_string()))?;
    let made = Command::new("sh")
        .args(["-c", KEEP, "sh", &dir.display().to_string()])
        .args(known)
        .env(KEEP_AS, "container")
        .stdout(to)
        .stderr(Stdio::piped())
        .output()
        .map_err(WorkError::Run)?;
    if made.status.success() {
        return Ok(out.to_path_buf());
    }
    refused(format!("the clone's unfinished work couldn't be packed: {}", String::from_utf8_lossy(&made.stderr).trim()))
}

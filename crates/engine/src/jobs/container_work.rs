//! `mork container-work <job>`: Mork's own work in a seat's container, by the order the container was handed. Git runs on
//! the seat's clone only there. What the work makes leaves on its output: one line of JSON, then the files it names.

use std::collections::BTreeSet;
use std::fs::File;
use std::io::{self, Read as _, Seek, SeekFrom, Write};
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
/// The report of a run's checks, and the output of its suite or of the install that failed before it.
pub const REPORT: &str = "final-checks.json";
pub const LOG: &str = "suite.out";
/// The most of that output that leaves the container: a longer one's end.
pub const LOG_MOST: u64 = 64 << 20;
/// In a clone: no turn has run in it yet, so its files are still Mork's to put back.
pub const UNUSED: &str = ".git/mork/unused";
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
    /// The project's install, whose words and exit are this program's own.
    Install(Install),
    /// The checks or the suite on one commit, as the merge queue runs them on the host.
    Run(super::work::Order),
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

/// The install's command, and the branch and the commit that a clone no turn has run in is put back to first.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Install {
    pub command: String,
    pub branch: String,
    pub at: String,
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
    match done(job) {
        Ok(code) => code,
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}

// A status, and the files that leave with it, by their names.
type Outcome = (Value, Vec<(&'static str, PathBuf)>);

// Removed with what it holds once its result has left.
struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn done(job: &str) -> Result<i32, WorkError> {
    let handed = super::mini::handed_work(job);
    let order: Order = files::read_json(&handed.join(ORDER))
        .map_err(io_err("the order"))?
        .ok_or_else(|| WorkError::Order("the container was handed no order".into()))?;
    let dir = Path::new(&order.dir);
    let scratch = Scratch(std::env::temp_dir().join(format!("mork-work-{}", mork_sys::getpid())));
    std::fs::create_dir_all(&scratch.0).map_err(io_err(scratch.0.display().to_string()))?;
    let handed = |b: &BundleIn| BundleIn { bundle: handed.join(&b.bundle).display().to_string(), ..b.clone() };
    let outcome = match &order.work {
        Work::Clone(f) => (clone(dir, f, &handed)?, Vec::new()),
        Work::Give(ins) => {
            ins.iter().try_for_each(|b| fetch_in(dir, &handed(b)))?;
            (json!({}), Vec::new())
        }
        Work::Read(r) => read(dir, r, &handed, &scratch.0.join(OUT))?,
        Work::Keep { known } => (json!({}), vec![(KEPT, kept(dir, known, &scratch.0.join(KEPT))?)]),
        Work::Install(i) => match install(dir, i)? {
            Ok(status) => (status, Vec::new()),
            Err(code) => return Ok(code),
        },
        Work::Run(run) => ran(dir, run, job, &scratch.0)?,
    };
    sent(outcome).map(|()| 0)
}

fn sent((status, files): Outcome) -> Result<(), WorkError> {
    let opened = files.into_iter().map(|(name, path)| {
        let f = File::open(&path)?;
        let len = f.metadata()?.len();
        Ok::<_, io::Error>((name.to_owned(), len, f))
    });
    let opened = opened.collect::<Result<Vec<_>, _>>().map_err(io_err("the result"))?;
    let files = opened.iter().map(|(name, len, _)| (name.clone(), *len)).collect();
    let mut line = serde_json::to_vec(&Header { status, files })
        .map_err(|source| WorkError::Json { what: "the result".into(), source })?;
    line.push(b'\n');
    let mut out = io::stdout().lock();
    let mut send = || {
        out.write_all(&line)?;
        // What a suite left running may still write to its log: no more than was named leaves.
        for (_, len, f) in &opened {
            io::copy(&mut f.take(*len), &mut out)?;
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
    let mark = || std::fs::create_dir_all(&handoff).and_then(|()| std::fs::write(dir.join(UNUSED), b""));
    mark().and_then(|()| std::fs::write(&made, b"")).map_err(io_err("the new clone"))?;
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
        return Ok((status, bundled.then(|| (OUT, out.to_path_buf())).into_iter().collect()));
    }
    moving(dir)
}

fn moving<T>(dir: &Path) -> Result<T, WorkError> {
    refused(format!(
        "{} changed {MOVES} times while it was read: a script that still runs in the container writes there",
        dir.display()
    ))
}

fn settled(dir: &Path) -> Result<Found, WorkError> {
    for _ in 0..MOVES {
        if let Some(found) = seen(dir)? {
            return Ok(found);
        }
    }
    moving(dir)
}

// The install's exit when it fails; else what it changed that Git sees, in words.
fn install(dir: &Path, i: &Install) -> Result<Result<Value, i32>, WorkError> {
    // What an earlier try left in an unused clone, a commit too, is nobody's.
    if dir.join(UNUSED).exists() {
        git_no_hooks(dir, &["checkout", "-q", "-f", "--no-track", "-B", &i.branch, &i.at])?;
        git_no_hooks(dir, &["clean", "-q", "-f", "-d"])?;
    }
    let before = settled(dir)?;
    let mut sh = Command::new("sh");
    sh.args(["-c", &i.command]).current_dir(dir).stdin(Stdio::null()).stdout(io::stderr());
    match sh.status().map_err(WorkError::Run)?.code() {
        Some(0) => Ok(Ok(json!({"changed": changed(&before, &settled(dir)?)}))),
        code => Ok(Err(code.unwrap_or(255))),
    }
}

fn changed((branch, head, dirty): &Found, now: &Found) -> Option<String> {
    let at = |h: &Option<String>| h.clone().unwrap_or_else(|| "no commit".into());
    if (branch, head) != (&now.0, &now.1) {
        return Some(format!("it moved the clone from {branch} at {} to {} at {}", at(head), now.0, at(&now.1)));
    }
    let of = |paths: &Vec<String>| paths.iter().cloned().collect::<BTreeSet<_>>();
    let paths: Vec<String> = of(dirty).symmetric_difference(&of(&now.2)).cloned().collect();
    let named = paths.iter().take(10).map(String::as_str).collect::<Vec<_>>().join(", ");
    (!paths.is_empty()).then(|| {
        format!(
            "it changed {} paths that Git doesn't ignore: {named}. Have the project ignore what its install writes",
            paths.len()
        )
    })
}

// The run's own files are beside the clone; a failed one's log is copied into it, for its builder to read.
fn ran(dir: &Path, order: &super::work::Order, job: &str, io: &Path) -> Result<Outcome, WorkError> {
    super::runner::final_run(dir, io, order)?;
    let status: Value = files::read_json(&io.join("final.json"))
        .map_err(io_err("the run's result"))?
        .ok_or_else(|| WorkError::Order("the run left no result".into()))?;
    let log = io.join(LOG);
    if status["install"].is_object() || (status["ran"] == true && status["exit"] != 0) {
        let copy = dir.join(mork_core::queue::suite_log::copy(job));
        let to = copy.parent().unwrap_or(dir);
        let copied = std::fs::create_dir_all(to).and_then(|()| std::fs::copy(&log, &copy));
        copied.map_err(io_err(copy.display().to_string()))?;
    }
    let mut files = vec![(REPORT, io.join(REPORT))];
    if log.exists() {
        files.push((LOG, end_of(log).map_err(io_err("the run's log"))?));
    }
    files.retain(|(_, path)| path.exists());
    Ok((status, files))
}

// The end of a log too long to leave whole, led by a line that says so.
fn end_of(log: PathBuf) -> io::Result<PathBuf> {
    let mut from = File::open(&log)?;
    let len = from.metadata()?.len();
    if len <= LOG_MOST {
        return Ok(log);
    }
    let line = format!("[This log is cut: only the end of its {len} bytes is here.]\n");
    let most = LOG_MOST.saturating_sub(line.len() as u64);
    from.seek(SeekFrom::Start(len - most))?;
    let cut = log.with_extension("cut");
    let mut to = File::create(&cut)?;
    to.write_all(line.as_bytes())?;
    io::copy(&mut from.take(most), &mut to)?;
    Ok(cut)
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

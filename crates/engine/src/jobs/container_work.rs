//! `mork container-work <job>`: Mork's own work in a seat's container, by the order the container was handed. Git runs on
//! the seat's clone only there. What the work makes leaves on its output: one line of JSON, then the files it names.

use std::collections::BTreeSet;
use std::fs::{File, Permissions};
use std::io::{self, Read as _, Seek, SeekFrom, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::container_clone::{Fresh, clone};
use super::work::{
    BundleIn, Order as RunOrder, WorkError, dirty_paths, fetch_forward, fetch_in, git, git_no_hooks, io_err, local_base,
};
use crate::files;
use crate::snapshots::tree;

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
/// The most of a builder's output that leaves the container: a longer one's end.
pub const LOG_MOST: u64 = 64 << 20;
/// The largest line of JSON that a result may begin with.
pub const HEADER_MOST: u64 = 1 << 20;
/// In a clone: no turn has run in it yet, so its files are still Mork's to put back.
pub const UNUSED: &str = ".git/mork/unused";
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
    Run(RunOrder),
    /// The same in a clone made for them alone, by the rules of the host's own: what they leave beside its files is theirs.
    Verify(RunOrder),
    /// A candidate, made in a container of its own: no clone is there, and it begins once a byte comes in.
    Candidate(RunOrder),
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

/// Hands a job what `fill` puts into a folder: the seat finds it under `to/<job>`, whole at once, in place of what an
/// earlier job was handed. What is there already stays.
pub(crate) fn hand_whole(to: &Path, job: &str, fill: impl FnOnce(&Path) -> io::Result<()>) -> io::Result<()> {
    let dest = to.join(job);
    if dest.exists() {
        return Ok(());
    }
    tree::remove(to)?;
    let part = to.join(format!(".{job}"));
    for dir in [to, part.as_path()] {
        std::fs::create_dir(dir)?;
        std::fs::set_permissions(dir, Permissions::from_mode(0o755))?;
    }
    fill(&part)?;
    std::fs::rename(part, dest)
}

/// The same file at `to`, or a copy where the two folders can't share one.
pub(crate) fn link_or_copy(from: &Path, to: &Path) -> io::Result<()> {
    std::fs::hard_link(from, to).or_else(|_| std::fs::copy(from, to).map(drop))
}

/// Hands `files`' order and bundles in under `to/<job>`, whole at once, in place of what earlier work was handed.
pub(crate) fn hand(to: &Path, job: &str, files: &Path) -> io::Result<()> {
    hand_whole(to, job, |part| {
        for file in std::fs::read_dir(files)? {
            let file = file?;
            let name = file.file_name();
            if name != ORDER && Path::new(&name).extension().is_none_or(|e| e != "bundle") {
                continue;
            }
            let there = part.join(&name);
            link_or_copy(&file.path(), &there)?;
            // Another user of the container reads it, whatever the engine's umask. The folder around it is this host user's alone.
            std::fs::set_permissions(&there, Permissions::from_mode(0o644))?;
        }
        Ok(())
    })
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
        Work::Clone(f) => (clone(dir, f, &handed, &scratch.0)?, Vec::new()),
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
        Work::Run(run) => ran(dir, run, Some(job), &scratch.0)?,
        Work::Verify(run) => ran(dir, run, None, &scratch.0)?,
        Work::Candidate(made) => candidate(made, &handed, &scratch.0)?,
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

pub(super) fn refused<T>(why: impl Into<String>) -> Result<T, WorkError> {
    Err(WorkError::Order(why.into()))
}

pub(super) type Found = (String, Option<String>, Vec<String>);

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

pub(super) fn settled(dir: &Path) -> Result<Found, WorkError> {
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

/// What an install changed between two reads of the clone that Git sees, in words.
pub(super) fn changed((branch, head, dirty): &Found, now: &Found) -> Option<String> {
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

// The run's own files are beside the clone; a failed one's log is copied into its builder's, for `job`, to read there.
fn ran(dir: &Path, order: &RunOrder, job: Option<&str>, io: &Path) -> Result<Outcome, WorkError> {
    super::runner::final_run(dir, io, order, job.is_some())?;
    let status: Value = files::read_json(&io.join("final.json"))
        .map_err(io_err("the run's result"))?
        .ok_or_else(|| WorkError::Order("the run left no result".into()))?;
    let log = io.join(LOG);
    let failed = status["install"].is_object() || (status["ran"] == true && status["exit"] != 0);
    if let Some(job) = job.filter(|_| failed) {
        let copy = dir.join(mork_core::queue::suite_log::copy(job));
        let to = copy.parent().unwrap_or(dir);
        let copied = std::fs::create_dir_all(to).and_then(|()| std::fs::copy(&log, &copy));
        copied.map_err(io_err(copy.display().to_string()))?;
    }
    let mut files = vec![(REPORT, io.join(REPORT))];
    if log.exists() {
        let sent = if job.is_some() { end_of(log).map_err(io_err("the run's log"))? } else { log };
        files.push((LOG, sent));
    }
    files.retain(|(_, path)| path.exists());
    Ok((status, files))
}

fn candidate(order: &RunOrder, handed: &impl Fn(&BundleIn) -> BundleIn, at: &Path) -> Result<Outcome, WorkError> {
    let mut order = order.clone();
    if let RunOrder::Candidate { head, on, pushed, .. } = &mut order {
        for b in [Some(head), Some(on), pushed.as_mut()].into_iter().flatten() {
            *b = handed(b);
        }
    }
    // Whoever made the container checks its memory limit first.
    io::stdin().read_exact(&mut [0]).map_err(io_err("the word to begin"))?;
    let (dir, io) = (at.join("tree"), at.join("io"));
    for made in [&dir, &io] {
        std::fs::create_dir(made).map_err(io_err(made.display().to_string()))?;
    }
    super::runner::candidate(&dir, &io, &order)?;
    let status: Value = files::read_json(&io.join("made.json"))
        .map_err(io_err("the candidate"))?
        .ok_or_else(|| WorkError::Order("no candidate was made".into()))?;
    let out = io.join(OUT);
    Ok((status, out.exists().then_some((OUT, out)).into_iter().collect()))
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
        .stdout(to)
        .stderr(Stdio::piped())
        .output()
        .map_err(WorkError::Run)?;
    if made.status.success() {
        return Ok(out.to_path_buf());
    }
    refused(format!("the clone's unfinished work couldn't be packed: {}", String::from_utf8_lossy(&made.stderr).trim()))
}

const KEEP: &str = r#"umask 077
d=$(mktemp -d) && trap 'rm -rf "$d"' EXIT && cd "$1" && shift && mkdir "$d/all" || exit 1
if [ -d .git/mork/handoff ]; then cp -RP .git/mork/handoff/. "$d/all/" || exit 1; fi
o=container; if [ -e "$d/all/$o" ]; then o=$o.mork; fi
mkdir "$d/all/$o" || exit 1
not=
for c in "$@"; do if git cat-file -e "$c^{commit}" 2>/dev/null; then not="$not ^$c"; fi; done
n=$(git rev-list --count HEAD --branches $not) || exit 1
if [ "$n" -gt 0 ]; then git bundle create -q "$d/all/$o/commits.bundle" HEAD --branches $not || exit 1; fi
i=$(git rev-parse --git-path index)
if [ -e "$i" ]; then cp "$i" "$d/index" || exit 1; fi
GIT_INDEX_FILE="$d/index" git add -A || exit 1
GIT_INDEX_FILE="$d/index" git diff --cached --binary HEAD > "$d/all/$o/changes.patch" || exit 1
[ -s "$d/all/$o/changes.patch" ] || rm "$d/all/$o/changes.patch"
rmdir "$d/all/$o" 2>/dev/null
chmod -R u+rwX "$d/all" && tar -cf - -C "$d/all" ."#;

/// Unpacks a pack that came from a seat's clone into the new folder `into`. GNU tar neither leaves the folder it unpacks
/// into nor follows a link it made there.
pub(crate) fn unpack(home: &Path, packed: &Path, into: &Path) -> Result<(), String> {
    let words = |e: io::Error| format!("{}: {e}", into.display());
    std::fs::create_dir_all(into).map_err(words)?;
    let (from, to) = (packed.display().to_string(), into.display().to_string());
    let argv = ["tar", "--no-same-owner", "--no-same-permissions", "-xf", &from, "-C", &to];
    const ENV: [&str; 11] = [
        "HOME",
        "PATH",
        "LANG",
        "USER",
        "LOGNAME",
        "XDG_CONFIG_HOME",
        "XDG_CACHE_HOME",
        "XDG_DATA_HOME",
        "XDG_STATE_HOME",
        "XDG_RUNTIME_DIR",
        "DBUS_SESSION_BUS_ADDRESS",
    ];
    let env: Vec<_> = ENV.into_iter().filter_map(|k| Some((k.to_owned(), std::env::var(k).ok()?))).collect();
    let out = super::launch::short_clean(
        home,
        &argv,
        Path::new("/"),
        std::time::Duration::from_secs(5 * 60),
        &env,
        Stdio::null(),
        Stdio::piped(),
    )
    .map_err(|e| format!("tar couldn't run: {e}"))?;
    if out.status.success() {
        return Ok(());
    }
    Err(format!("tar failed: {}", String::from_utf8_lossy(&out.stderr).trim()))
}

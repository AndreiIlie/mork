//! The job folder (1.4.2): written whole by the engine, then the supervisor's records.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use mork_types::job::{Claim, ExitRecord, JobSpec, RunInfo};

use crate::files;

/// What a turn's `end` file says when the turn is asked to end because it has reported.
pub const REPORTED: &str = "reported";

/// The files of a job folder, which goes three days after its job settled. Whatever still needs one of them by then has to
/// be named in `runtime::upkeep::jobs_in_use`.
#[derive(Debug, Clone)]
pub struct JobDir {
    pub dir: PathBuf,
}

impl JobDir {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }
    pub fn spec_path(&self) -> PathBuf {
        self.dir.join("job.json")
    }
    pub fn stdin(&self) -> PathBuf {
        self.dir.join("stdin")
    }
    pub fn io(&self) -> PathBuf {
        self.dir.join("io")
    }
    pub fn lock(&self) -> PathBuf {
        self.dir.join("lock")
    }
    pub fn claim_path(&self) -> PathBuf {
        self.dir.join("claim.json")
    }
    pub fn run_path(&self) -> PathBuf {
        self.dir.join("run.json")
    }
    pub fn out(&self) -> PathBuf {
        self.dir.join("out.jsonl")
    }
    /// When the engine read the stream's parts (fac-206).
    pub fn stamps(&self) -> PathBuf {
        self.dir.join("out.stamps")
    }
    /// The digests of the login tokens that were known while the job ran.
    pub fn masks(&self) -> PathBuf {
        self.dir.join("out.masks")
    }
    pub fn err(&self) -> PathBuf {
        self.dir.join("err.log")
    }
    pub fn exit_path(&self) -> PathBuf {
        self.dir.join("exit.json")
    }
    pub fn sup_log(&self) -> PathBuf {
        self.dir.join("sup.log")
    }
    /// Asks a container's turn to end, whoever follows it: empty for a stop, else `REPORTED`.
    pub fn end(&self) -> PathBuf {
        self.dir.join("end")
    }
    /// What a container's turn brought out of its clone once it ended: the findings that its seat wrote.
    pub fn findings(&self) -> PathBuf {
        self.dir.join("findings.pack")
    }
    /// All that a container's turn was told on its CLI's stdin, written here before it is sent.
    pub fn fed(&self) -> PathBuf {
        self.dir.join("in.jsonl")
    }
    /// The process Docker runs for a container's turn, kept by its Mini-Mork.
    pub fn container_turn(&self) -> PathBuf {
        self.dir.join("container-turn.json")
    }
    /// The messages delivered into a live turn, `<seq>.json` each, for its supervisor to feed it (fac-389).
    pub fn input(&self) -> PathBuf {
        self.dir.join("input")
    }

    pub fn exists(&self) -> bool {
        self.dir.join("job.json").exists()
    }
    pub fn spec(&self) -> io::Result<Option<JobSpec>> {
        files::read_json(&self.spec_path())
    }
    pub fn claim(&self) -> io::Result<Option<Claim>> {
        files::read_json(&self.claim_path())
    }
    pub fn run(&self) -> io::Result<Option<RunInfo>> {
        files::read_json(&self.run_path())
    }
    pub fn exit(&self) -> io::Result<Option<ExitRecord>> {
        files::read_json(&self.exit_path())
    }

    /// Whether a supervisor holds the lock now.
    pub fn lock_held(&self) -> bool {
        match fs::File::open(self.lock()) {
            Ok(f) => matches!(mork_sys::lock_is_free(&f), Ok(false)),
            Err(_) => false,
        }
    }
}

/// What the engine writes before the supervisor starts.
#[derive(Debug, Clone)]
pub struct NewFolder<'a> {
    pub spec: &'a JobSpec,
    pub stdin: &'a [u8],
    /// Files written into `io/`.
    pub io_files: &'a [(String, Vec<u8>)],
}

/// Puts message `seq` in a live turn's `input/`, whole, for its supervisor to read (fac-389).
pub fn deliver(dir: &JobDir, seq: u64, delivery: &crate::cli::live::Delivery) -> io::Result<()> {
    files::write_json(&dir.input().join(format!("{seq}.json")), delivery)
}

/// Writes the folder under a temporary name and renames it into place whole (1.4.2.1).
/// A folder already in place is left as it is.
pub fn write(jobs_dir: &Path, new: &NewFolder<'_>) -> io::Result<JobDir> {
    write_with_bundles(jobs_dir, new, &BTreeMap::new())
}

pub(crate) fn write_with_bundles(
    jobs_dir: &Path,
    new: &NewFolder<'_>,
    bundles: &BTreeMap<String, String>,
) -> io::Result<JobDir> {
    let id = new.spec.id.as_str();
    let dest = jobs_dir.join(id);
    if dest.join("job.json").exists() {
        return Ok(JobDir::new(dest));
    }
    fs::create_dir_all(jobs_dir)?;
    let tmp = jobs_dir.join(format!(".tmp-{id}"));
    if tmp.exists() {
        fs::remove_dir_all(&tmp)?;
    }
    fs::create_dir_all(tmp.join("io"))?;
    fs::create_dir_all(tmp.join("input"))?;
    files::write_json(&tmp.join("job.json"), new.spec)?;
    files::write_whole(&tmp.join("stdin"), new.stdin)?;
    for (name, bytes) in new.io_files {
        let p = tmp.join("io").join(name);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(p, bytes)?;
    }
    // The export remains available if recovery has to start the folder again.
    for (name, source) in bundles {
        if !fs::symlink_metadata(source)?.is_file() {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, format!("{source} is not a regular file")));
        }
        fs::hard_link(source, tmp.join("io").join(name))?;
    }
    fs::rename(&tmp, &dest)?;
    Ok(JobDir::new(dest))
}

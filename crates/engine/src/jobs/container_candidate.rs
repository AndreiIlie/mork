//! `mork container-candidate <Mork home> <job>`: one candidate of a container card, made by Git in a new Docker container
//! that has nothing of the host's but one read-only folder. Its result goes to the job's `io/`.

use std::collections::BTreeSet;
use std::fs::{DirBuilder, File, Permissions};
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::container_build::{container_gone, image_id, patiently, succeeded};
use super::container_work::{HEADER_MOST, hand};
use super::docker_attach::client::DockerClient;
use super::docker_attach::frame::{FrameReader, PrefixedReader, StreamKind};
use super::docker_attach::http::Upgraded;
use super::docker_attach::owned::{CANDIDATE_LABEL, Candidate};
use super::docker_attach::rootless;
use super::folder::JobDir;
use crate::files;
use crate::git::import;
use crate::lock::Lock;
use crate::paths::Home;

/// The files of the job's `io/`: what this program is asked for, and what the container brought out.
pub const ORDER: &str = "candidate.json";
pub const RESULT: &str = "candidate.out";
/// Names the image of such a job in its environment, and tells it from one in a wall.
pub const IMAGE_ENV: &str = "MORK_CANDIDATE_IMAGE";

// In the job's folder under `candidates/`: the order again, written before Docker is asked for anything, and beside it
// what the container sees.
const ASKED: &str = "asked.json";
const HANDED: &str = "run";

const MOST: u64 = import::MOST + HEADER_MOST;

/// What the container is made of, fixed when the job is recorded.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Order {
    /// The project's image, by name or ID, and the socket of the Docker that has it.
    pub image: String,
    pub docker: PathBuf,
    /// The name and address that its commits carry.
    pub author: (String, String),
}

pub fn main(args: &[String]) -> i32 {
    let [home, job] = args else {
        eprintln!("usage: mork container-candidate <Mork home> <job>");
        return 2;
    };
    let home = Home::new(home);
    let made = made(&home, job);
    // What stays now is removed once the job has settled.
    let _ = removed(&home, job);
    match made {
        Ok(true) => 0,
        Ok(false) => 1,
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}

// False when the work in the container failed: its own last words are the reason.
fn made(home: &Home, job: &str) -> Result<bool, String> {
    let io = home.job(job).join("io");
    let order: Order = files::read_json(&io.join(ORDER))
        .map_err(|e| format!("the candidate's order: {e}"))?
        .ok_or("the candidate has no order")?;
    let docker = DockerClient::from_socket(order.docker.clone())?;
    rootless::check(&docker)??;
    let image_id = image_id(&docker, &order.image)?;
    let words = |e: io::Error| format!("the candidate's folder: {e}");
    let folder = filled(home, job, &io).map_err(words)?;
    files::write_json(&folder.join(ASKED), &order).map_err(words)?;
    let name = name_of(home, job);
    let (author, email) = &order.author;
    let env = ["AUTHOR", "COMMITTER"]
        .map(|who| [format!("GIT_{who}_NAME={author}"), format!("GIT_{who}_EMAIL={email}")])
        .concat();
    let handed = folder.join(HANDED).display().to_string();
    docker.create_candidate(Candidate { name: &name, image_id: &image_id, job, folder: &handed, env: &env })?;
    let mut attached = docker.attach_raw(&name)?;
    docker.start_container(&name)?;
    let started = docker.inspect_container(&name)?;
    if started.state.running {
        let pid = i32::try_from(started.state.pid).map_err(|_| format!("invalid pid {}", started.state.pid))?;
        rootless::limited(pid, &started.id)??;
        // The work waits for this byte. One that ended meanwhile says why itself.
        let _ = attached.stream.write_all(b"\n");
    }
    brought(attached, &io.join(RESULT), || succeeded(&docker, &name, "candidate"))
}

// Read to its end, so that the work's own failure is told rather than what it cut short.
fn brought(attached: Upgraded, to: &Path, succeeded: impl FnOnce() -> Result<bool, String>) -> Result<bool, String> {
    let words = |e: io::Error| format!("the candidate's result: {e}");
    let mut result = File::create(to).map_err(words)?;
    let mut frames = FrameReader::new(PrefixedReader::new(attached.trailing, attached.stream));
    let mut len = 0;
    while let Some(frame) = frames.next_frame()? {
        if frame.stream == StreamKind::Stderr {
            io::stderr().write_all(&frame.payload).map_err(|e| format!("the candidate's log: {e}"))?;
            continue;
        }
        len += frame.payload.len() as u64;
        if len <= MOST {
            result.write_all(&frame.payload).map_err(words)?;
        }
    }
    if !succeeded()? {
        return Ok(false);
    }
    if len > MOST {
        return Err(format!("the candidate brought out more than {} MiB", MOST >> 20));
    }
    result.sync_all().map_err(words)?;
    Ok(true)
}

// The job's folder, with this program and what the job is handed in the part that the container sees.
fn filled(home: &Home, job: &str, io: &Path) -> io::Result<PathBuf> {
    let all = home.candidates();
    DirBuilder::new().recursive(true).mode(0o700).create(&all)?;
    // Docker takes no path through a link for the one that it gives back.
    let folder = all.canonicalize()?.join(job);
    let handed = folder.join(HANDED);
    DirBuilder::new().mode(0o700).create(&folder)?;
    std::fs::create_dir(&handed)?;
    // Another user of the container reads it, whatever the engine's umask.
    std::fs::set_permissions(&handed, Permissions::from_mode(0o755))?;
    let program = handed.join("mork");
    std::fs::copy(std::env::current_exe()?, &program)?;
    std::fs::set_permissions(&program, Permissions::from_mode(0o755))?;
    hand(&handed.join("work"), job, io)?;
    Ok(folder)
}

// Several homes may share one Docker.
fn name_of(home: &Home, job: &str) -> String {
    let hash = files::sha256_hex(format!("{}\n{job}", home.root().display()).as_bytes());
    format!("mork-candidate-{}", &hash[..16])
}

// Removes what the job left: its container, then its folder, which stays while Docker doesn't answer for the container.
fn removed(home: &Home, job: &str) -> Result<(), String> {
    let folder = home.candidates().join(job);
    let words = |e: io::Error| format!("{}: {e}", folder.display());
    if let Some(order) = files::read_json::<Order>(&folder.join(ASKED)).map_err(words)? {
        let docker = DockerClient::from_socket(order.docker)?;
        let name = name_of(home, job);
        patiently(|| container_gone(&docker, &name, CANDIDATE_LABEL))?;
    }
    match std::fs::remove_dir_all(&folder) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(words(e)),
        _ => Ok(()),
    }
}

/// The candidates' jobs that have ended and left something, none in `unsettled`.
pub fn leftovers(home: &Home, unsettled: &BTreeSet<&str>) -> Vec<String> {
    let folders = files::child_dirs(&home.candidates()).unwrap_or_default();
    let jobs = folders.iter().filter_map(|f| f.file_name()?.to_str().map(str::to_owned));
    jobs.filter(|job| !unsettled.contains(job.as_str()) && !JobDir::new(home.job(job)).lock_held()).collect()
}

/// Removes what those jobs left, one caller at a time; what couldn't be removed is said and stays for a later call.
pub fn remove(home: &Home, jobs: &[String]) -> Vec<String> {
    static ONE: Lock<()> = Lock::new(());
    let _one = ONE.lock();
    jobs.iter()
        .filter_map(|job| removed(home, job).err())
        .map(|e| format!("what a candidate left stays for now: {e}"))
        .collect()
}

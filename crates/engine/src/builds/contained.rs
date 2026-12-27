//! Builds of Mork in a Docker container of their own, when its project has a container section: what each one's job is
//! made of, and what an ended one left. `jobs::container_build` is the job itself.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use mork_types::config::{Config, ContainerConfig};
use mork_types::job::{JobKind, JobSpec, WallMode};
use mork_types::{AgentKey, JobId};

use super::{BuildError, WEB_ENV, io};
use crate::jobs::container_build::{self, ORDER, Order, SOURCE};
use crate::jobs::context::Context;
use crate::jobs::docker_attach::rootless;
use crate::jobs::folder::JobDir;
use crate::jobs::work::NO_HOOKS;
use crate::lock::Lock;
use crate::paths::Home;
use crate::{clock, files, git};

// Names the image of a container build, and tells it from one in a wall once it has ended.
const IMAGE_ENV: &str = "MORK_BUILD_IMAGE";

// How long a folder may be there before the job it was made for: another process may be writing that one now.
const NEW: Duration = Duration::from_secs(60);

pub(super) fn is(spec: &JobSpec) -> bool {
    spec.env.contains_key(IMAGE_ENV)
}

/// Refuses a build that a container card owes while Mork's project has no container section any more.
pub fn section_stands(config: &Config) -> Result<(), String> {
    let id = config.mork.project.as_ref().ok_or(BuildError::NoSelfBuild)?;
    if config.projects.get(id).is_some_and(|p| p.container.is_some()) {
        return Ok(());
    }
    Err(format!(
        "the card that landed it ran in containers, so its build runs only in one, and [projects.{id}.container] is \
         gone. Put that section back before a retry: a retry without it builds on the host."
    ))
}

/// The job of one build in a container, with the commit's archive and the build's order in a folder of its own.
pub(super) fn prepare(
    ctx: &Context,
    section: &ContainerConfig,
    repo: &Path,
    full: &str,
    now: i64,
) -> Result<JobSpec, BuildError> {
    let home = &ctx.home;
    // A file of the commit could otherwise have a command of the checkout's Git config run on the host.
    if !repo.starts_with(home.mirrors()) {
        git::checkout::trusted(home, repo)?;
    }
    let docker = rootless::socket().map_err(BuildError::Bad)?;
    let listed = [NO_HOOKS.as_slice(), &["ls-tree", full, "--", "web/package.json"]].concat();
    let web = !git::git(home, repo, &listed, Duration::from_secs(20))?.is_empty();
    let owner = AgentKey::new("mork/build");
    let id = crate::random::job_id(now, &owner, &home.jobs()).map_err(io("build job id"))?;
    let folder = folder_of(home, id.as_str());
    let order = Order {
        commit: full.to_owned(),
        web,
        image: section.image.clone(),
        docker,
        container: container_of(home, &id),
        io: home.job(id.as_str()).join("io"),
    };
    if let Err(e) = write(home, repo, &folder, &order) {
        let _ = std::fs::remove_dir_all(&folder);
        return Err(e);
    }
    let mut env = BTreeMap::from([
        ("MORK_JOB".to_owned(), id.to_string()),
        ("MORK_BUILD_COMMIT".to_owned(), full.to_owned()),
        (IMAGE_ENV.to_owned(), order.image),
    ]);
    if web {
        env.insert(WEB_ENV.to_owned(), "1".to_owned());
    }
    let argv = vec![ctx.bin.display().to_string(), "container-build".to_owned(), folder.display().to_string()];
    let places = ctx.unwalled_places(&order.io, Vec::new(), Vec::new(), None, &[]);
    let mut spec = ctx.spec(&id, JobKind::Build, &owner, argv, "/", &places, env, Some(Vec::new()), now);
    spec.wall = WallMode::None;
    spec.mounts.clear();
    Ok(spec)
}

// The order last: a folder without one never asked Docker for anything.
fn write(home: &Home, repo: &Path, folder: &Path, order: &Order) -> Result<(), BuildError> {
    let at = folder.display().to_string();
    std::fs::create_dir_all(folder).map_err(io(&at))?;
    let source = folder.join(SOURCE);
    git::archive(home, repo, &NO_HOOKS, &order.commit, &source)?;
    std::fs::File::open(&source).and_then(|f| f.sync_all()).map_err(io(&at))?;
    files::write_json(&folder.join(ORDER), order).map_err(io(&at))
}

/// Where a container build's own files are until it has ended and its container is gone.
pub fn folder_of(home: &Home, job: &str) -> PathBuf {
    home.builds().join("src").join(job)
}

// Several homes may share one Docker, and its name's last part says where the search for a free network begins.
fn container_of(home: &Home, id: &JobId) -> String {
    let hash = files::sha256_hex(format!("{}\n{id}", home.root().display()).as_bytes());
    format!("mork-build-{}", &hash[..16])
}

/// The folders of container builds that have ended, none of a job in `unsettled` or of one another process runs.
pub fn leftovers(home: &Home, unsettled: &BTreeSet<&str>) -> Vec<PathBuf> {
    let mut found = files::child_dirs(&home.builds().join("src")).unwrap_or_default();
    found.retain(|folder| {
        let Some(name) = folder.file_name().and_then(|n| n.to_str()) else { return false };
        // A build in a wall has its commit's folder here.
        let is_commit = name.len() == 40 && name.bytes().all(|b| b.is_ascii_hexdigit());
        !is_commit && !unsettled.contains(name) && has_ended(&JobDir::new(home.job(name)), folder)
    });
    found
}

fn has_ended(job: &JobDir, folder: &Path) -> bool {
    if job.exists() {
        return job.claim_path().exists() && !job.lock_held();
    }
    let made = std::fs::metadata(folder).and_then(|m| m.modified()).ok();
    made.and_then(|t| clock::system_time().duration_since(t).ok()).is_some_and(|age| age > NEW)
}

/// Removes what those builds left, one caller at a time; what couldn't be removed is said and stays for a later call.
pub fn remove(folders: &[PathBuf]) -> Vec<String> {
    static ONE: Lock<()> = Lock::new(());
    let _one = ONE.lock();
    let left = folders.iter().filter(|f| f.exists());
    left.filter_map(|f| container_build::removed(f).err())
        .map(|e| format!("what a build left stays for now: {e}"))
        .collect()
}

// Mork's own work in a full card's containers: its bundles made on the host, its order and bundles handed in, and its
// result read back under fixed names and limits. Git runs on a seat's clone in the container alone.

use std::fs::{File, Permissions};
use std::io::{self, BufRead, BufReader, Read};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use mork_core::container::clones::{self, Work as Place};
use mork_core::decide::{Event, JobEnd};
use mork_types::job::{InContainer, JobKind, WallMode};
use mork_types::state::Job;
use mork_types::work::Purpose;
use mork_types::{AgentKey, JobId, Sha};
use serde_json::{Value, json};

use super::work::{Plan, done, failed, finished, plan};
use super::work_plan::Worktree;
use super::{Engine, Input};
use crate::git::{import, mirror};
use crate::jobs::container_work::{Fresh, Header, KEPT, ORDER, OUT, Order, Read as Reading, Work};
use crate::jobs::docker_attach::owned::BINARY;
use crate::jobs::folder::JobDir;
use crate::jobs::mini::Folder;
use crate::jobs::work::BundleIn;

// The largest pack of a removed container's unfinished work.
const KEPT_MOST: u64 = 1 << 30;
const HEADER_MOST: u64 = 1 << 20;

/// The container a card's work is planned for, and whether the seat it is for has its clone there already.
pub(super) struct Contained {
    pub name: String,
    pub cloned: bool,
}

impl Engine {
    /// Where the work is done: true when the host has no part in it, or not yet.
    pub(super) fn contained_work(&mut self, purpose: &Purpose) -> bool {
        match clones::work(&self.state, purpose) {
            Place::Host => return false,
            Place::Waits => self.pipe.work.wait(purpose),
            Place::Refused(why) => self.work_refused(purpose, &why, crate::clock::now_ms()),
            Place::In(_) => self.prepare_work(purpose),
        }
        true
    }

    pub(super) fn contained(&self, purpose: &Purpose) -> Option<Contained> {
        let Place::In(name) = clones::work(&self.state, purpose) else { return None };
        let cloned = self.state.containers.get(&name).is_some_and(|c| c.stands.is_some());
        Some(Contained { name, cloned })
    }

    /// Puts what the job is given where its container sees it, once.
    pub(super) fn hand_work(&self, id: &JobId) -> io::Result<()> {
        let Some(job) = self.state.jobs.get(id).filter(|j| j.purpose.is_some()) else { return Ok(()) };
        let Some(within) = &job.spec.container else { return Ok(()) };
        let to = Folder::of(&self.opts.home, &within.name)?.work();
        hand(&to, id.as_str(), &self.job_dir(id).io())
    }

    /// Reads such a job's result on a worker; false for any other job.
    pub(super) fn read_contained(&mut self, job: &Job, purpose: &Purpose, dir: &JobDir) -> bool {
        let Some(within) = &job.spec.container else { return false };
        let work = match self.worktree(purpose) {
            Ok(work) => work,
            Err(why) => {
                self.finish_work(job, failed(why));
                return true;
            }
        };
        let handed = Folder::of(&self.opts.home, &within.name).map(|f| f.work().join(job.id.as_str()));
        let lock = self.pipe.locks.of(&work.card.project);
        self.pipe.work.settling.insert(job.id.clone(), work.card.id.clone());
        let (job, purpose, out, io, tx) = (job.id.clone(), purpose.clone(), dir.out(), dir.io(), self.tx.clone());
        std::thread::spawn(move || {
            let _held = lock.lock();
            let end = received(&out, &io).and_then(|status| work.ended_in_container(&purpose, status));
            // The whole result is in the job's `io/` now: its files aren't kept twice.
            if end.is_ok() {
                let _ = File::create(&out);
            }
            if let Ok(handed) = handed {
                let _ = std::fs::remove_dir_all(handed);
            }
            let _ = tx.send(Input::CandidateRead { job, end: Box::new(end.unwrap_or_else(failed)) });
        });
        true
    }

    /// A job whose handed files couldn't be written ends as failed.
    pub(super) fn unhanded(&mut self, id: &JobId, e: &io::Error) {
        let words = format!("its container couldn't be handed what it needs: {e}");
        self.apply(&Event::JobEnded { id: id.clone(), end: JobEnd::Failed { words } });
    }
}

/// Makes the planned job one of its container's.
pub(super) fn in_container(job: &mut Job, name: String) {
    let spec = &mut job.spec;
    spec.mounts.clear();
    spec.env.clear();
    spec.wall = WallMode::None;
    spec.argv.push(job.id.to_string());
    spec.container = Some(InContainer { name, env: Default::default(), cwd: None });
}

/// Hands `files`' order and bundles in under `to/<job>`, whole at once, in place of what earlier work was handed.
pub(super) fn hand(to: &Path, job: &str, files: &Path) -> io::Result<()> {
    let dest = to.join(job);
    if dest.exists() {
        return Ok(());
    }
    if to.exists() {
        std::fs::remove_dir_all(to)?;
    }
    let part = to.join(format!(".{job}"));
    for dir in [to, part.as_path()] {
        std::fs::create_dir(dir)?;
        std::fs::set_permissions(dir, Permissions::from_mode(0o755))?;
    }
    for file in std::fs::read_dir(files)? {
        let file = file?;
        let name = file.file_name();
        if name != ORDER && Path::new(&name).extension().is_none_or(|e| e != "bundle") {
            continue;
        }
        let there = part.join(&name);
        // Another user of the container reads it, whatever the engine's umask. `containers/` is this host user's alone.
        std::fs::hard_link(file.path(), &there).or_else(|_| std::fs::copy(file.path(), &there).map(drop))?;
        std::fs::set_permissions(&there, Permissions::from_mode(0o644))?;
    }
    std::fs::rename(part, dest)
}

/// Reads what the work brought out: its status, written to `io` beside the one file it may name.
pub(super) fn received(out: &Path, io: &Path) -> Result<Value, String> {
    let words = |e: io::Error| format!("its result couldn't be read: {e}");
    let opened = File::open(out).map_err(words)?;
    // Emptied once it was read whole: a try before this one did.
    if opened.metadata().map_err(words)?.len() == 0
        && let Some(status) = crate::files::read_json(&io.join("status.json")).map_err(words)?
    {
        return Ok(status);
    }
    let mut from = BufReader::new(opened);
    let mut line = Vec::new();
    from.by_ref().take(HEADER_MOST).read_until(b'\n', &mut line).map_err(words)?;
    let header: Header = serde_json::from_slice(&line).map_err(|e| format!("its result isn't valid: {e}"))?;
    let file = match header.files.as_slice() {
        [] => None,
        [(name, len)] if name == OUT && *len <= import::MOST => Some((OUT, *len)),
        [(name, len)] if name == KEPT && *len <= KEPT_MOST => Some((KEPT, *len)),
        _ => return Err("its result names a file that isn't expected, or one that is too large".into()),
    };
    if let Some((name, len)) = file {
        let mut to = File::create(io.join(name)).map_err(words)?;
        let got = io::copy(&mut from.by_ref().take(len), &mut to).map_err(words)?;
        if got != len {
            return Err(format!("its result ended after {got} of {name}'s {len} bytes"));
        }
        to.sync_all().map_err(words)?;
    }
    if from.read(&mut [0]).map_err(words)? != 0 {
        return Err("its result goes on after its last file".into());
    }
    crate::files::write_json(&io.join("status.json"), &header.status).map_err(words)?;
    Ok(header.status)
}

impl Worktree {
    fn ended_in_container(&self, purpose: &Purpose, status: Value) -> Result<JobEnd, String> {
        match purpose {
            // A later run's clone forks from the base before its tip (fac-111).
            Purpose::Clone { at, .. } => {
                let tip = self.card.base_tip.as_ref().filter(|t| *t != at);
                let fork = tip.map(|tip| {
                    let m = mirror::ensure(&self.home, &self.card.project)?;
                    let base = mirror::merge_base(&self.home, &m, at.as_str(), tip.as_str());
                    Ok::<_, String>(base.unwrap_or_else(|_| at.to_string()))
                });
                Ok(finished(json!({"fork": fork.transpose()?.unwrap_or_else(|| at.to_string())})))
            }
            Purpose::SeatClone { .. } => Ok(done()),
            _ => Ok(finished(status)),
        }
    }

    pub(super) fn plan_contained(
        &self,
        within: &Contained,
        purpose: &Purpose,
        exports: &mut Vec<PathBuf>,
    ) -> Result<Plan, String> {
        let argv = vec![BINARY.to_owned(), "container-work".to_owned()];
        let mut pl = plan(purpose, JobKind::Bundle, argv, "", &self.card.project);
        pl.container = Some(within.name.clone());
        let mut from = Bundles { of: self, pl: &mut pl, exports };
        let work = match purpose {
            Purpose::Clone { at, branch, .. } => Work::Clone(self.fresh(&mut from, at, Some(branch))?),
            Purpose::SeatClone { agent, at, .. } => self.seat_clone(&mut from, within, agent, at)?,
            Purpose::Opening { .. } => {
                Work::Read(Reading { past: None, fork_in: None, base_in: None, local_base: None })
            }
            Purpose::Bundle { base_in, recover, refresh, .. } => {
                let past = recover.as_ref().or(self.card.fork.as_ref()).or(self.card.base_tip.as_ref());
                let past = past.ok_or("the card has no fork point")?;
                let base = base_in.as_ref().or(refresh.as_ref());
                let base_ref = format!("refs/remotes/origin/{}", self.project.base);
                Work::Read(Reading {
                    // A refresh brings a base in and takes no head out (fac-333).
                    past: refresh.is_none().then(|| past.to_string()),
                    fork_in: recover.as_ref().map(|f| from.add("fork", f, "refs/mork/fork".into())).transpose()?,
                    base_in: base.map(|b| from.add("base", b, base_ref)).transpose()?,
                    local_base: base.and_then(|_| self.local_base()),
                })
            }
            _ => return Err("nothing of a container card runs on the host".into()),
        };
        let order = Order { dir: clones::place(&self.card.project), work };
        pl.files.insert(ORDER.into(), serde_json::to_string(&order).map_err(|e| e.to_string())?);
        Ok(pl)
    }

    fn seat_clone(
        &self,
        from: &mut Bundles<'_>,
        within: &Contained,
        agent: &AgentKey,
        at: &Sha,
    ) -> Result<Work, String> {
        let branch = self.card.branch.as_deref().ok_or("the card has no branch")?;
        if within.cloned {
            return Ok(Work::Give(vec![from.add("start", at, format!("refs/remotes/origin/{branch}"))?]));
        }
        // Only the builder stands on the branch: no other seat's commits are the card's.
        let own = (*agent == clones::builder(&self.card.id)).then_some(branch);
        self.fresh(from, at, own).map(Work::Clone)
    }

    fn local_base(&self) -> Option<String> {
        (self.card.branch.as_deref() != Some(self.project.base.as_str())).then(|| self.project.base.clone())
    }

    fn fresh(&self, from: &mut Bundles<'_>, at: &Sha, branch: Option<&str>) -> Result<Fresh, String> {
        let remote = |b: &str| format!("refs/remotes/origin/{b}");
        // Past the base's tip, a clone has it beside its branch.
        let tip = self.card.base_tip.as_ref().filter(|t| *t != at);
        let of = self.card.branch.as_deref().filter(|_| tip.is_some()).unwrap_or(&self.project.base);
        let start = from.add("start", at, remote(of))?;
        let base = tip.map(|t| from.add("base", t, remote(&self.project.base))).transpose()?;
        let (branch, local_base) = (branch.map(str::to_owned), self.local_base());
        Ok(Fresh { start, branch, base, local_base, author: self.author.clone() })
    }
}

// Bundles made for one job: in its folder, and named there by their file alone.
struct Bundles<'a> {
    of: &'a Worktree,
    pl: &'a mut Plan,
    exports: &'a mut Vec<PathBuf>,
}

impl Bundles<'_> {
    fn add(&mut self, what: &str, commit: &Sha, into: String) -> Result<BundleIn, String> {
        let b = self.of.bundle_in(self.pl, self.exports, what, commit, into)?;
        Ok(BundleIn { bundle: format!("{what}.bundle"), ..b })
    }
}

// Mork's own work in a full card's containers: its bundles made on the host, its order and bundles handed in, and its
// result read back under fixed names and limits. Git runs on a seat's clone in the container alone.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{self, BufRead, BufReader, Read};
use std::path::{Path, PathBuf};

use mork_core::container::clones::{self, Work as Place};
use mork_core::container::verify;
use mork_core::decide::{Event, JobEnd};
use mork_types::checks::Checks;
use mork_types::job::{InContainer, JobKind, WallMode};
use mork_types::state::Job;
use mork_types::work::Purpose;
use mork_types::{AgentKey, JobId, Sha};
use serde_json::{Value, json};

use super::queue_work::Judge;
use super::work::{Plan, done, failed, finished, plan};
use super::work_plan::{UNMERGED, Worktree, local_base};
use super::{Engine, Input};
use crate::git::{import, mirror};
use crate::jobs::container_candidate::{self, IMAGE_ENV};
use crate::jobs::container_clone::{Beside, Fresh};
use crate::jobs::container_work::{
    HEADER_MOST, Header, Install, KEPT, LOG, LOG_MOST, ORDER, OUT, Order, REPORT, Read as Reading, Work, hand,
};
use crate::jobs::docker_attach::owned::BINARY;
use crate::jobs::docker_attach::rootless;
use crate::jobs::folder::JobDir;
use crate::jobs::mini::Folder;
use crate::jobs::runner::FinalChecks;
use crate::jobs::work::{BundleIn, Order as RunOrder, REBASED};
use crate::paths::Home;

// The largest pack of a removed container's unfinished work.
const KEPT_MOST: u64 = 1 << 30;
// The largest report of a project's checks.
const REPORT_MOST: u64 = 16 << 20;

/// The container a card's work is planned for, and the commit that the clone in it stands at, once it has one.
pub(super) struct Contained {
    pub name: String,
    pub stands: Option<Sha>,
}

impl Engine {
    /// Where the work is done: true when the host has no part in it, or not yet.
    pub(super) fn contained_work(&mut self, purpose: &Purpose) -> bool {
        match clones::work(&self.state, &self.ctx.config, purpose) {
            Place::Host => return false,
            Place::Waits => self.pipe.work.wait(purpose),
            Place::Refused(why) => self.work_refused(purpose, &why, crate::clock::now_ms()),
            Place::In(_) | Place::Apart => self.prepare_work(purpose),
        }
        true
    }

    pub(super) fn contained(&self, purpose: &Purpose) -> Option<Contained> {
        let Place::In(name) = clones::work(&self.state, &self.ctx.config, purpose) else { return None };
        let stands = self.state.containers.get(&name).and_then(|c| c.stands.clone());
        Some(Contained { name, stands })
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
        let image = self.state.containers.get(&within.name).and_then(|c| c.image_id.clone()).unwrap_or_default();
        // Only the words of failed checks are masked by them.
        let checks = matches!(purpose, Purpose::Check { .. } | Purpose::TrainRun { .. });
        let secrets = if checks { self.settings_secrets() } else { Default::default() };
        // A finding the operator resolved is no longer to be raised by the round (fac-298).
        let resolved = match purpose {
            Purpose::SeatClone { card, round: Some(_), .. } => self.operator_resolved(card),
            _ => Vec::new(),
        };
        let verify = verify::does(&work.card, purpose) && matches!(purpose, Purpose::TrainRun { .. });
        let logs = if verify { self.log_places(&work.card) } else { Vec::new() };
        let by = Judge { job: job.id.to_string(), image, secrets, checks: job.checks_by.clone(), resolved, logs };
        let handed = Folder::of(&self.opts.home, &within.name).map(|f| f.work().join(job.id.as_str()));
        let lock = self.pipe.locks.of(&work.card.project);
        self.pipe.work.settling.insert(job.id.clone(), work.card.id.clone());
        let (job, purpose, out, io, tx) = (job.id.clone(), purpose.clone(), dir.out(), dir.io(), self.tx.clone());
        std::thread::spawn(move || {
            let _held = lock.lock();
            let end =
                received(&out, &io, verify).and_then(|status| work.ended_in_container(&purpose, status, &io, &by));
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

/// Makes the planned job the host's part of a container that it makes from `image` and removes itself.
pub(super) fn apart(job: &mut Job, home: &Home, image: String) {
    let spec = &mut job.spec;
    spec.mounts.clear();
    spec.env = BTreeMap::from([("MORK_JOB".to_owned(), job.id.to_string()), (IMAGE_ENV.to_owned(), image)]);
    spec.wall = WallMode::None;
    spec.argv.extend([home.root().display().to_string(), job.id.to_string()]);
}

// The most a file that leaves a container may hold; none for a name nothing brings out.
// A verification container goes with its run, so its install or suite log leaves whole as on the host.
fn most(name: &str, verify: bool) -> Option<u64> {
    match name {
        OUT => Some(import::MOST),
        KEPT => Some(KEPT_MOST),
        REPORT => Some(REPORT_MOST),
        LOG if verify => Some(u64::MAX),
        LOG => Some(LOG_MOST),
        _ => None,
    }
}

// The work brings out one file, or a run's report and log.
fn expected(files: &[(String, u64)], verify: bool) -> bool {
    let names: Vec<&str> = files.iter().map(|(name, _)| name.as_str()).collect();
    let together = names.len() < 2 || names == [REPORT, LOG];
    together && files.iter().all(|(name, len)| most(name, verify).is_some_and(|m| *len <= m))
}

/// Reads what the work brought out: its status, written to `io` beside the files it names.
pub(super) fn received(out: &Path, io: &Path, verify: bool) -> Result<Value, String> {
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
    if !expected(&header.files, verify) {
        return Err("its result names a file that isn't expected, or one that is too large".into());
    }
    for (name, len) in &header.files {
        let len = *len;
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
    fn ended_in_container(&self, purpose: &Purpose, status: Value, io: &Path, by: &Judge) -> Result<JobEnd, String> {
        match purpose {
            Purpose::Clone { at, .. } => {
                Ok(finished(json!({"fork": super::work_end::fork_of(&self.home, &self.card, at.as_str())?})))
            }
            Purpose::SeatClone { round: Some(_), .. } => {
                let seen = super::work_end::read_report(io, REBASED).unwrap_or(status["rebased"].clone());
                let imported = super::container_findings::import_host_findings(&self.home, &self.card, &by.job)?;
                Ok(finished(json!({"resolved": by.resolved, "rebased": seen, "imported": imported})))
            }
            Purpose::SeatClone { .. } => Ok(done()),
            Purpose::Install { .. } => status["changed"].as_str().map_or(Ok(done()), |words| Err(words.to_owned())),
            Purpose::Check { .. } | Purpose::TrainRun { .. } => self.ran_in_container(purpose, &status, io, by),
            _ => Ok(finished(status)),
        }
    }

    /// The plan of what a container card has done in no container of its seats: its candidate.
    pub(super) fn plan_apart(&self, purpose: &Purpose, exports: &mut Vec<PathBuf>) -> Result<Plan, String> {
        if !matches!(purpose, Purpose::Candidate { .. }) {
            return Err("nothing of a container card runs on the host".into());
        }
        let id = &self.card.project;
        let section = self.project.container.as_ref().ok_or_else(|| {
            format!(
                "{} runs in containers, so its candidate is made only in one, and [projects.{id}.container] is gone. \
                 Put that section back before a retry",
                self.card.id
            )
        })?;
        let bin = self.argv.first().cloned().ok_or("Mork's own program has no path")?;
        let mut pl = plan(purpose, JobKind::Bundle, vec![bin, "container-candidate".to_owned()], "/", id);
        pl.apart = Some(section.image.clone());
        let mut from = Bundles { of: self, pl: &mut pl, exports };
        let made = self.candidate_order(purpose, Vec::new(), |what, at, into| from.add(what, at, into))?;
        let order = Order { dir: clones::place(id), work: Work::Candidate(made) };
        let (image, docker, author) = (section.image.clone(), rootless::socket()?, self.author.clone());
        let host = container_candidate::Order { image, docker, author };
        let json = |e: serde_json::Error| e.to_string();
        pl.files.insert(ORDER.into(), serde_json::to_string(&order).map_err(json)?);
        pl.files.insert(container_candidate::ORDER.into(), serde_json::to_string(&host).map_err(json)?);
        Ok(pl)
    }

    pub(super) fn plan_contained(
        &self,
        within: &Contained,
        purpose: &Purpose,
        exports: &mut Vec<PathBuf>,
    ) -> Result<Plan, String> {
        let argv = vec![BINARY.to_owned(), "container-work".to_owned()];
        let kind = match purpose {
            Purpose::Install { .. } => JobKind::Install,
            Purpose::Check { .. } | Purpose::TrainRun { .. } => JobKind::Check,
            _ => JobKind::Bundle,
        };
        let mut pl = plan(purpose, kind, argv, "", &self.card.project);
        pl.container = Some(within.name.clone());
        let mut from = Bundles { of: self, pl: &mut pl, exports };
        let work = match purpose {
            Purpose::Clone { at, branch, .. } => Work::Clone(self.fresh(&mut from, at, Some(branch))?),
            Purpose::SeatClone { at, round: Some(n), .. } => {
                Work::Clone(self.round_clone(&mut from, at, *n, within.stands.is_some())?)
            }
            Purpose::SeatClone { agent, at, .. } if *agent == verify::key(&self.card.id) => {
                Work::Clone(self.candidate_clone(&mut from, at)?)
            }
            Purpose::SeatClone { agent, at, .. } => self.seat_clone(&mut from, within, agent, at)?,
            Purpose::Opening { .. } => {
                Work::Read(Reading { past: None, fork_in: None, base_in: None, local_base: None })
            }
            Purpose::Bundle { base_in, recover, refresh, .. } => {
                let past = self.past(recover.as_ref())?;
                let base = base_in.as_ref().or(refresh.as_ref());
                Work::Read(Reading {
                    // A refresh brings a base in and takes no head out (fac-333).
                    past: refresh.is_none().then(|| past.to_string()),
                    fork_in: recover.as_ref().map(|f| from.add("fork", f, "refs/mork/fork".into())).transpose()?,
                    base_in: base.map(|b| from.add("base", b, self.import_ref(purpose))).transpose()?,
                    local_base: base.and_then(|_| self.own_local_base()),
                })
            }
            Purpose::Install { .. } => {
                let command = self.project.install.clone().ok_or("the project has no install any more")?;
                let branch = self.card.branch.clone().ok_or("the card has no branch")?;
                let at = within.stands.as_ref().ok_or("the builder has no clone yet")?.to_string();
                Work::Install(Install { command, branch, at })
            }
            Purpose::Check { head, fork, .. } => Work::Run(self.run_order((head, false), Some(fork), None, None)?),
            Purpose::TrainRun { commit, on, checks, test, .. } => {
                let base = checks.then_some(on);
                let own = verify::does(&self.card, purpose);
                let order = self.run_order((commit, own), base, self.project.install.clone(), test.clone())?;
                if own { Work::Verify(order) } else { Work::Run(order) }
            }
            _ => return Err("nothing of a container card runs on the host".into()),
        };
        let order = Order { dir: clones::place(&self.card.project), work };
        let checks = self.project.active_checks();
        if matches!(purpose, Purpose::Check { .. } | Purpose::TrainRun { checks: true, .. }) {
            pl.checks_by = checks.map(Checks::by);
        }
        let order = serde_json::to_string(&order).map_err(|e| e.to_string())?;
        pl.files.insert(ORDER.into(), super::queue_work::exact(order, checks)?);
        Ok(pl)
    }

    // `own`, the clone is the run's alone; `base`, for the checks to run against it.
    fn run_order(
        &self,
        (expect, own): (&Sha, bool),
        base: Option<&Sha>,
        install: Option<String>,
        test: Option<String>,
    ) -> Result<RunOrder, String> {
        let checks = base.map(|base| {
            let k = self.project.active_checks().ok_or("the project has no checks any more")?;
            Ok::<_, String>(FinalChecks::of(k, base.as_str(), own))
        });
        let (expect, checks) = (expect.to_string(), checks.transpose()?);
        Ok(RunOrder::Final { expect, install, checks, test, cargo: None, restore: None })
    }

    fn seat_clone(
        &self,
        from: &mut Bundles<'_>,
        within: &Contained,
        agent: &AgentKey,
        at: &Sha,
    ) -> Result<Work, String> {
        let branch = self.card.branch.as_deref().ok_or("the card has no branch")?;
        if within.stands.is_some() {
            return Ok(Work::Give(vec![from.add("start", at, format!("refs/remotes/origin/{branch}"))?]));
        }
        // Only the builder stands on the branch: no other seat's commits are the card's.
        let own = (*agent == clones::builder(&self.card.id)).then_some(branch);
        self.fresh(from, at, own).map(Work::Clone)
    }

    // A candidate's clone in its verification container, on the branch and with the refs that its clone on the host has.
    fn candidate_clone(&self, from: &mut Bundles<'_>, at: &Sha) -> Result<Fresh, String> {
        let k = mork_core::queue::order::candidate(&self.card).ok_or("its candidate was given up")?;
        let branch = self.card.branch.clone().ok_or("the card has no branch")?;
        let start = from.add("start", at, format!("refs/remotes/origin/{branch}"))?;
        let mut held = Beside::default();
        let dest = self.card.review.as_deref().and_then(|r| r.dest.as_deref()).unwrap_or(&self.project.base);
        from.beside(&mut held, at, ("base", &k.on), format!("refs/remotes/origin/{dest}"))?;
        let (author, round) = (self.author.clone(), Some(held));
        Ok(Fresh { start, branch: Some(branch), base: None, local_base: None, author, round })
    }

    fn own_local_base(&self) -> Option<String> {
        local_base(&self.card, self.card.branch.as_deref().unwrap_or_default(), &self.project.base)
    }

    fn fresh(&self, from: &mut Bundles<'_>, at: &Sha, branch: Option<&str>) -> Result<Fresh, String> {
        let (into, tip) = self.start_of(at.as_str(), self.card.branch.as_deref().ok_or("the card has no branch")?);
        let start = from.add("start", at, into)?;
        let base_ref = format!("refs/remotes/origin/{}", self.project.base);
        let base = tip.map(|t| from.add("base", t, base_ref)).transpose()?;
        // Its clone may replace a lost one that the PR's head was brought into, for a merge still asked of it.
        let pushed = self.card.join.as_ref().filter(|j| j.pushed && branch.is_some());
        let mut held = Beside::default();
        if let Some(j) = pushed {
            from.beside(&mut held, at, ("pushed", &j.tip), mork_core::queue::joins::pushed_ref(&j.tip))?;
        }
        let (branch, local_base) = (branch.map(str::to_owned), self.own_local_base());
        let round = pushed.map(|_| held);
        Ok(Fresh { start, branch, base, local_base, author: self.author.clone(), round })
    }

    // A review seat's clone for round `n` at `at`, with the round's base and the round before beside it.
    fn round_clone(&self, from: &mut Bundles<'_>, at: &Sha, n: u32, again: bool) -> Result<Fresh, String> {
        let round = self.card.review.as_deref().and_then(|r| r.rounds.iter().find(|r| r.n == n));
        let round = round.ok_or("the review no longer has that round")?;
        let branch = self.card.branch.as_deref().ok_or("the card has no branch")?;
        let start = from.add("start", at, format!("refs/remotes/origin/{branch}"))?;
        let mut held = Beside { again, ..Beside::default() };
        let dest = self.card.review.as_deref().and_then(|r| r.dest.as_deref()).unwrap_or(&self.project.base);
        from.beside(&mut held, at, ("base", &round.base), format!("refs/remotes/origin/{dest}"))?;
        let before = self.previous_round(round)?;
        if let Some((commit, into)) = &before.at {
            from.beside(&mut held, at, ("previous", commit), into.clone())?;
        }
        for (what, commit, into) in &before.extra {
            from.beside(&mut held, at, (what, commit), (*into).to_owned())?;
            held.passing.push((*into).to_owned());
        }
        if before.unmerged {
            from.pl.files.insert(REBASED.into(), UNMERGED.into());
        }
        held.rebase_previous = before.rebase;
        Ok(Fresh { start, branch: None, base: None, local_base: None, author: self.author.clone(), round: Some(held) })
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

    // A commit beside `at`: a ref alone where `at` holds it, else a bundle too.
    fn beside(
        &mut self,
        held: &mut Beside,
        at: &Sha,
        (what, commit): (&str, &Sha),
        into: String,
    ) -> Result<(), String> {
        let m = mirror::ensure(&self.of.home, &self.of.card.project)?;
        if mirror::is_ancestor(&self.of.home, &m, commit.as_str(), at.as_str()) {
            held.refs.push((into, commit.to_string()));
        } else {
            held.ins.push(self.add(what, commit, into)?);
        }
        Ok(())
    }
}

use std::collections::BTreeSet;
use std::path::Path;

use mork_core::container::verify;
use mork_core::decide::JobEnd;
use mork_core::queue::order::candidate;
use mork_types::review::DiffSize;
use mork_types::state::Job;
use mork_types::work::{Made, Purpose};
use mork_types::{JobId, Sha};

use super::container_work::received;
use super::work::{failed, finished};
use super::work_end::read_report;
use super::work_plan::Worktree;
use super::{Engine, Input};
use crate::git::{import, mirror};
use crate::jobs::container_candidate::{IMAGE_ENV, RESULT};
use crate::jobs::container_work::OUT;
use crate::jobs::folder::JobDir;

impl Engine {
    pub(super) fn read_candidate(&mut self, job: &Job, purpose: &Purpose, dir: &JobDir) -> bool {
        if !matches!(purpose, Purpose::Candidate { .. }) {
            return false;
        }
        let work = match self.worktree(purpose) {
            Ok(work) => work,
            Err(why) => {
                self.finish_work(job, failed(why));
                return true;
            }
        };
        let paths = mork_core::reviews::gate::paths(&self.state, &work.card);
        let before = mork_core::reviews::gate::last_read(&self.state, &work.card);
        let apart = job.spec.env.contains_key(IMAGE_ENV);
        let lock = self.pipe.locks.of(&work.card.project);
        self.pipe.work.settling.insert(job.id.clone(), work.card.id.clone());
        let (job, purpose, io, tx) = (job.id.clone(), purpose.clone(), dir.io(), self.tx.clone());
        std::thread::spawn(move || {
            let _held = lock.lock();
            let end = work.made(&purpose, (&io, apart), &paths, before.as_ref()).unwrap_or_else(failed);
            let _ = tx.send(Input::CandidateRead { job, end: Box::new(end) });
        });
        true
    }

    pub(super) fn candidate_read(&mut self, id: &JobId, end: JobEnd) {
        self.pipe.work.settling.remove(id);
        let Some(job) = self.state.jobs.get(id).filter(|j| j.settled.is_none()).cloned() else { return };
        if !job.stop_requested && self.read_review_threads(&job, &end) {
            return;
        }
        self.finish_work(&job, if job.stop_requested { JobEnd::Stopped } else { end });
    }
}

impl Worktree {
    // The commit made goes into the mirror as `refs/train/<card>`; a conflict names its paths alone (4.12.1). `apart`, it
    // was made in a container, which only its result has left.
    pub(super) fn made(
        &self,
        purpose: &Purpose,
        (io, apart): (&Path, bool),
        paths: &BTreeSet<String>,
        before: Option<&(Sha, Sha)>,
    ) -> Result<JobEnd, String> {
        let Purpose::Candidate { head, retry, .. } = purpose else { return Err("not a candidate".into()) };
        let v = match apart {
            true => received(&io.join(RESULT), io, false)?,
            false => read_report(io, "made.json").ok_or("it wrote no made.json")?,
        };
        let mut m: Made = serde_json::from_value(v).map_err(|e| format!("what it made: {e}"))?;
        if !m.conflicts.is_empty() || (retry.is_some() && m.commit.as_ref() != Some(head)) {
            return Ok(finished(serde_json::to_value(m).map_err(|e| e.to_string())?));
        }
        let mir = mirror::ensure(&self.home, &self.card.project)?;
        if apart {
            self.import_apart(&m, &mir, purpose, &io.join(OUT))?;
        } else if retry.is_none() {
            self.import_made(&m, &mir, &io.join(OUT))?;
        }
        if retry.is_none() {
            self.read_contents(&mut m, &mir, purpose, paths, before)?;
        }
        m.cargo = if apart { self.has_cargo(&m, &mir)? } else { self.complete_clone(purpose)? };
        m.image = self.image(&m)?;
        let end = finished(serde_json::to_value(m).map_err(|e| e.to_string())?);
        if apart {
            // All of it is in the job's `io/` under its own names now.
            let _ = std::fs::File::create(io.join(RESULT));
        }
        Ok(end)
    }

    fn train_ref(&self) -> String {
        format!("refs/train/{}", self.card.id)
    }

    fn import_made(&self, m: &Made, mir: &Path, bundle: &Path) -> Result<(), String> {
        if !bundle.is_file() {
            return Ok(());
        }
        let got = mirror::bundle_in(&self.home, mir, bundle, &self.train_ref())?;
        if m.commit.as_ref().map(Sha::as_str) != Some(got.as_str()) {
            return Err(format!("the bundle holds {got}, not the candidate its result named"));
        }
        Ok(())
    }

    // A container's word is taken for nothing that the mirror can tell: a new commit holds all that it was made of, and
    // the tree is the commit's own.
    fn import_apart(&self, m: &Made, mir: &Path, purpose: &Purpose, bundle: &Path) -> Result<(), String> {
        let Purpose::Candidate { card, head, on, pushed, .. } = purpose else { return Err("not a candidate".into()) };
        let (Some(commit), Some(tree)) = (&m.commit, &m.tree) else {
            return Err("its candidate named no commit or tree".into());
        };
        let given: Vec<&str> = [Some(head), Some(on), pushed.as_ref()].into_iter().flatten().map(Sha::as_str).collect();
        if bundle.is_file() {
            let name = format!("refs/heads/{}", self.card.branch.as_deref().unwrap_or(card.as_str()));
            let e = import::Expected { name: &name, head: commit.as_str(), on: &given };
            import::checked(&self.home, mir, bundle, &self.train_ref(), e)?;
        } else if !given.contains(&commit.as_str()) {
            return Err(format!("it brought no bundle of {commit}, which is none of the commits it was given"));
        }
        if mirror::tree(&self.home, mir, commit.as_str()).as_deref() != Some(tree.as_str()) {
            return Err(format!("the tree that its result named, {tree}, isn't that of {commit}"));
        }
        Ok(())
    }

    // Whether the commit has a `Cargo.toml` that is a file or a link.
    fn has_cargo(&self, m: &Made, mir: &Path) -> Result<bool, String> {
        let Some(commit) = &m.commit else { return Ok(false) };
        let found = mirror::contents_at(&self.home, mir, commit.as_str(), &["Cargo.toml"])?;
        Ok(found.values().any(|entry| entry.starts_with("100") || entry.starts_with("120")))
    }

    // The project's copy files go into a host card's clone; whether it has a `Cargo.toml` then.
    fn complete_clone(&self, purpose: &Purpose) -> Result<bool, String> {
        let Purpose::Candidate { card, clone, .. } = purpose else { return Err("not a candidate".into()) };
        let dir = self.home.trains().join(format!("{card}-{clone}"));
        for f in &self.project.copy {
            super::work_end::copy_in(&Path::new(&self.project.repo).join(f), &dir, f)
                .map_err(|e| format!("the copy file {f}: {e}"))?;
        }
        Ok(dir.join("Cargo.toml").symlink_metadata().is_ok_and(|m| m.is_file() || m.is_symlink()))
    }

    // The image that a verification container would run the candidate's commands in, if it has any to run.
    fn image(&self, m: &Made) -> Result<Option<String>, String> {
        let p = &self.project;
        let runs = p.active_checks().is_some() || !p.test.trim().is_empty();
        let apart = candidate(&self.card).is_some_and(|k| verify::takes(&self.card, k, m));
        if !runs || !(apart || verify::serves(&self.card)) {
            return Ok(None);
        }
        let set = p.container.as_ref().ok_or("mork.toml no longer has the project's container section")?;
        super::containers::image_id(&set.image).map(Some)
    }

    fn read_contents(
        &self,
        m: &mut Made,
        mir: &Path,
        purpose: &Purpose,
        paths: &BTreeSet<String>,
        before: Option<&(Sha, Sha)>,
    ) -> Result<(), String> {
        let Purpose::Candidate { head, on, .. } = purpose else { return Err("not a candidate".into()) };
        let Some(commit) = &m.commit else { return Ok(()) };
        let home = &self.home;
        m.contents = mirror::contents(home, mir, on.as_str(), commit.as_str())?;
        let mut changed: BTreeSet<String> = m.contents.keys().cloned().collect();
        let rest: Vec<&str> = paths.iter().map(String::as_str).filter(|f| !m.contents.contains_key(*f)).collect();
        m.contents.extend(mirror::contents_at(home, mir, commit.as_str(), &rest)?);
        if mork_core::reviews::gate::entry(&self.card) {
            let (files, lines) = mirror::changed(home, mir, on.as_str(), commit.as_str())?;
            m.diff_size = Some(DiffSize { lines, files: files.len() as u64 });
            let last = self.card.review.as_deref().and_then(|r| r.last_current());
            let changes = match last {
                Some(r) if r.head.as_ref() == Some(head) => None,
                Some(r) => {
                    let from = r.head.as_ref().unwrap_or(&r.commit);
                    let paths = mirror::paths_changed(home, mir, from.as_str(), head.as_str())?;
                    // A change inherited from the destination leaves the candidate as the last round read it.
                    let merged = mirror::paths_changed(home, mir, r.commit.as_str(), commit.as_str()).ok();
                    let kept = |p: &&String| merged.as_ref().is_none_or(|m| m.contains(*p));
                    let paths: Vec<&str> = paths.iter().filter(kept).map(String::as_str).collect();
                    Some(mirror::contents_at(home, mir, commit.as_str(), &paths)?)
                }
                None => Some(m.contents.clone()),
            };
            m.contents.extend(changes.iter().flat_map(|c| c.clone()));
            m.review_changes = changes;
        }
        let Some((commit, base)) = before else { return Ok(()) };
        let Ok(previous) = mirror::paths_changed(home, mir, base.as_str(), commit.as_str()) else { return Ok(()) };
        // A revert still needs review even when the candidate now matches its base (fac-468).
        changed.extend(previous);
        m.contents.retain(|path, _| changed.contains(path));
        if let Some(changes) = &mut m.review_changes {
            changes.retain(|path, _| changed.contains(path));
        }
        Ok(())
    }
}

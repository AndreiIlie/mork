// A project's `npm ci` snapshots in the install paths (fac-986): the key of an owed install or train run, the fill
// job a miss starts and the installs wait for, its publishing when it ends, and the restore a hit's job is given.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use mork_core::decide::JobEnd;
use mork_types::config::NpmCi;
use mork_types::job::{JobKind, WallMode};
use mork_types::state::Job;
use mork_types::work::Purpose;
use mork_types::{CardId, Sha};
use serde_json::json;

use super::Engine;
use super::work::{finished, plan};
use crate::git::mirror;
use crate::jobs::restore::Restore;
use crate::snapshots::{Input, Manifest, Store, key};

// How long a key whose fill failed runs the ordinary install before it is filled again.
const BACKOFF_MS: i64 = 10 * 60 * 1000;

#[derive(Debug, Clone)]
struct Resolved {
    project: String,
    cfg: NpmCi,
    manifest: Manifest,
}

#[derive(Debug, Default)]
pub(super) struct Snapshots {
    // By owed purpose, read once: none where its checkout has no snapshot.
    resolved: BTreeMap<String, Option<Resolved>>,
    // By key, when its fill last failed.
    failed: BTreeMap<String, i64>,
}

impl Snapshots {
    pub(super) fn forget(&mut self, purpose: &str) {
        self.resolved.remove(purpose);
    }
}

fn staging_of(job: &Job) -> Option<PathBuf> {
    Path::new(job.spec.host_cwd()).parent().map(Path::to_path_buf)
}

impl Engine {
    // The commit a walled install's or train run's checkout stands at, as far as the engine knows: the runner
    // checks the checkout's own files against the entry before it copies.
    fn snapshot_commit(&self, purpose: &Purpose) -> Option<(CardId, Sha)> {
        if self.ctx.mode == WallMode::None {
            return None;
        }
        match purpose {
            Purpose::Install { card, cloned: Some(c) } => Some((card.clone(), c.at.clone())),
            Purpose::Install { card, cloned: None } => self.state.jobs.values().rev().find_map(|j| match &j.purpose {
                Some(Purpose::Clone { card: c, at, .. }) if c == card => Some((card.clone(), at.clone())),
                _ => None,
            }),
            Purpose::TrainRun { card, commit, unwalled: false, .. } => Some((card.clone(), commit.clone())),
            _ => None,
        }
    }

    fn resolve_snapshot(&self, card: &CardId, commit: &Sha) -> Result<Option<Resolved>, String> {
        let project = self.card(card)?.project;
        let p = self.project(&project)?;
        let Some(cfg) = p.npm_ci.filter(|_| p.install.is_some()) else { return Ok(None) };
        let home = &self.opts.home;
        let m = home.mirrors().join(project.as_str());
        let paths = key::paths(&cfg);
        let paths: Vec<&str> = paths.iter().map(String::as_str).collect();
        let files = key::files(&mirror::contents_at(home, &m, commit.as_str(), &paths)?)?;
        let read = |path: &str| -> Result<Vec<u8>, String> {
            let entry = files.get(path).and_then(Option::as_ref).ok_or_else(|| format!("{path} is not committed"))?;
            Ok(mirror::blob(home, &m, key::blob(entry))?)
        };
        if let Some(why) = key::unsupported(&read(key::PACKAGE)?, &read(key::LOCK)?, &files) {
            return Err(why);
        }
        let path_var = self.ctx.path_var(&self.ctx.project_toolchains(Some(project.as_str())));
        let toolchain =
            key::toolchain(&path_var).ok_or("node, or npm's own package, is not found on the job's PATH")?;
        let settings = key::settings(&self.ctx.config.mork.env);
        let key = key::key(project.as_str(), &cfg.command, &files, &[&toolchain, &settings]);
        let manifest = Manifest { key, files, size: crate::snapshots::tree::Size::default() };
        Ok(Some(Resolved { project: project.as_str().to_owned(), cfg, manifest }))
    }

    /// Whether `purpose` waits for its snapshot's fill, started here on a miss. An entry there, a checkout with no
    /// snapshot and a fill that failed lately each let it start now.
    pub(super) fn wait_for_snapshot(&mut self, purpose: &Purpose) -> bool {
        let Some((card, commit)) = self.snapshot_commit(purpose) else { return false };
        let pk = purpose.key();
        if !self.pipe.snapshots.resolved.contains_key(&pk) {
            let resolved = self.resolve_snapshot(&card, &commit).unwrap_or_else(|why| {
                self.log(&format!("{card}: no npm ci snapshot, its install runs: {why}"));
                None
            });
            self.pipe.snapshots.resolved.insert(pk.clone(), resolved);
        }
        let Some(r) = self.pipe.snapshots.resolved.get(&pk).cloned().flatten() else { return false };
        let key = &r.manifest.key;
        if Store::new(&self.opts.home, &r.project).has(key) {
            return false;
        }
        let filling =
            |j: &Job| j.settled.is_none() && matches!(&j.purpose, Some(Purpose::Snapshot { key: k, .. }) if k == key);
        let now = crate::clock::now_ms();
        if !self.state.jobs.values().any(filling) {
            if self.pipe.snapshots.failed.get(key).is_some_and(|at| now - at < BACKOFF_MS) {
                return false;
            }
            if let Err(why) = self.start_fill(&r, now) {
                self.log(&format!("{card}: the npm ci snapshot {key} couldn't be filled, its install runs: {why}"));
                self.pipe.snapshots.failed.insert(key.clone(), now);
                return false;
            }
        }
        self.pipe.work.wait(purpose);
        true
    }

    // The fill: the command in a staging folder holding the keyed files as committed, shown where the project's
    // clones are, with a home of its own and neither a clone nor the entries.
    fn start_fill(&mut self, r: &Resolved, now: i64) -> Result<(), String> {
        let home = &self.opts.home;
        let m = home.mirrors().join(&r.project);
        let mut inputs = Vec::new();
        for (path, entry) in r.manifest.files.iter().filter_map(|(p, e)| Some((p, e.as_ref()?))) {
            let bytes = mirror::blob(home, &m, key::blob(entry))?;
            inputs.push(Input { path: path.clone(), executable: entry.starts_with("100755"), bytes });
        }
        let store = Store::new(home, &r.project);
        let name = crate::random::uuid().map_err(|e| e.to_string())?;
        let staging = store.stage(&name, &inputs, &r.manifest).map_err(|e| format!("its staging folder: {e}"))?;
        let purpose = Purpose::Snapshot { project: r.project.as_str().into(), key: r.manifest.key.clone() };
        let work = staging.join("work").display().to_string();
        let argv = vec!["sh".into(), "-c".into(), r.cfg.command.clone()];
        let mut pl = plan(&purpose, JobKind::Install, argv, &work, &r.project).rw(work.clone()).in_clone(work);
        pl.home = Some(staging.join("home"));
        if self.launch_work(&purpose, pl, now) {
            return Ok(());
        }
        store.remove_staging(&staging);
        Err("its job couldn't start".into())
    }

    /// The restore of `purpose`'s job: its key's entry, when it is there as the job is planned.
    pub(super) fn snapshot_restore(&self, purpose: &Purpose) -> Option<Restore> {
        let r = self.pipe.snapshots.resolved.get(&purpose.key())?.as_ref()?;
        let store = Store::new(&self.opts.home, &r.project);
        let key = &r.manifest.key;
        if !store.has(key) {
            return None;
        }
        store.touch(key);
        Some(Restore {
            key: key.clone(),
            entry: store.entry(key).display().to_string(),
            files: r.manifest.files.clone(),
            after: r.cfg.after.clone(),
        })
    }

    /// A fill ended with `code`: its tree published, only now that nothing of it runs. Its result says whether its
    /// key has an entry.
    pub(super) fn snapshot_filled(&self, job: &Job, project: &str, code: i32) -> JobEnd {
        let published = match staging_of(job) {
            Some(staging) if code == 0 => Store::new(&self.opts.home, project).publish(&staging).map(|_| ()),
            Some(_) => Err(format!("its command exited with {code}")),
            None => Err("it has no staging folder".into()),
        };
        finished(json!({"published": published.is_ok(), "why": published.err()}))
    }

    /// A fill's job ended, however: a key left without an entry backs off, and its staging folder goes.
    pub(super) fn snapshot_ended(&mut self, job: &Job, end: &JobEnd) {
        let Some(Purpose::Snapshot { project, key }) = &job.purpose else { return };
        let reply = match end {
            JobEnd::Finished { reply: Ok(v), .. } => Some(v),
            _ => None,
        };
        let line = if reply.is_some_and(|v| v["published"] == true) {
            format!("snapshot {key}: published")
        } else {
            self.pipe.snapshots.failed.insert(key.clone(), crate::clock::now_ms());
            let why = reply.and_then(|v| v["why"].as_str()).unwrap_or("its job ended early");
            format!("snapshot {key}: not published: {why}")
        };
        self.log(&format!("{project}: {line}"));
        let out = std::fs::OpenOptions::new().append(true).open(self.job_dir(&job.id).out());
        let _ = out.and_then(|mut f| std::io::Write::write_all(&mut f, format!("{line}\n").as_bytes()));
        let store = Store::new(&self.opts.home, project.as_str());
        if let Some(staging) = staging_of(job) {
            store.remove_staging(&staging);
        }
        let keep = self.ctx.config.projects.get(project).and_then(|p| p.npm_ci.as_ref()).map(|n| n.keep);
        store.evict(keep.and_then(|k| usize::try_from(k).ok()).unwrap_or(0));
    }

    /// At start: staging folders of no running fill, entries beyond each bound and stores no project keeps go.
    pub(super) fn sweep_snapshots(&self) {
        let fills = self.state.jobs.values().filter(|j| j.settled.is_none());
        let live: BTreeSet<PathBuf> =
            fills.filter(|j| matches!(j.purpose, Some(Purpose::Snapshot { .. }))).filter_map(staging_of).collect();
        let keep = |n: &NpmCi| usize::try_from(n.keep).unwrap_or(usize::MAX);
        let keeps = (self.ctx.config.projects.iter())
            .filter_map(|(name, p)| Some((name.as_str().to_owned(), keep(p.npm_ci.as_ref()?))))
            .collect();
        crate::snapshots::sweep(&self.opts.home, &keeps, &live);
    }
}

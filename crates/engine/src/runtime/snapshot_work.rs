// A project's `npm ci` snapshots in the install paths (fac-986): the key of an owed install or train run, the fill
// job a miss starts and the installs wait for, its publishing when it ends, and the restore a hit's job is given.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use mork_core::decide::JobEnd;
use mork_types::config::NpmCi;
use mork_types::job::{ExitRecord, JobKind, WallMode};
use mork_types::state::Job;
use mork_types::work::Purpose;
use mork_types::{CardId, JobId, Sha};
use serde_json::json;

use super::work::{failed, finished, plan};
use super::{Engine, Input};
use crate::git::mirror;
use crate::jobs::restore::Restore;
use crate::snapshots::{Input as SnapshotInput, Manifest, Store, key};

// How long a key whose fill failed runs the ordinary install before it is filled again.
const BACKOFF_MS: i64 = 10 * 60 * 1000;

#[derive(Debug, Clone)]
struct Resolved {
    project: String,
    cfg: NpmCi,
    manifest: Manifest,
}

pub struct SnapshotSettled {
    pub job: JobId,
    pub end: JobEnd,
    pub line: String,
    pub backoff: bool,
}

enum SettleKind {
    Exited(i32),
    Stopped,
    Cut,
    Failed(String),
}

#[derive(Debug, Default)]
pub(super) struct Snapshots {
    // By owed purpose, read once: none where its checkout has no snapshot.
    resolved: BTreeMap<String, Option<Resolved>>,
    // By snapshot key, owed purposes waiting for that key's fill to settle.
    waiting: BTreeMap<String, Vec<Purpose>>,
    // By key, when its fill last failed.
    failed: BTreeMap<String, i64>,
    // Fill jobs settling on a worker thread (publish, staging removal, eviction).
    pub(super) settling: BTreeSet<JobId>,
    // Per-project lock for store mutations (publish, eviction, startup sweep).
    locks: super::actions::Locks,
}

impl Snapshots {
    pub(super) fn forget(&mut self, purpose: &str) {
        self.resolved.remove(purpose);
        for list in self.waiting.values_mut() {
            list.retain(|p| p.key() != purpose);
        }
        self.waiting.retain(|_, list| !list.is_empty());
    }

    pub(super) fn is_waiting(&self, purpose: &str) -> bool {
        self.waiting.values().any(|list| list.iter().any(|p| p.key() == purpose))
    }

    fn wait(&mut self, key: &str, purpose: &Purpose) {
        let list = self.waiting.entry(key.to_owned()).or_default();
        if !list.contains(purpose) {
            list.push(purpose.clone());
        }
    }

    fn take_waiting(&mut self, key: &str) -> Vec<Purpose> {
        self.waiting.remove(key).unwrap_or_default()
    }
}

fn publish_outcome(store: &Store, key: &str, staging: Option<&Path>, kind: SettleKind) -> (JobEnd, String, bool) {
    match kind {
        SettleKind::Exited(0) => match staging {
            Some(dir) => match store.publish(dir) {
                Ok(_) => {
                    (finished(json!({"published": true, "why": null})), format!("snapshot {key}: published"), false)
                }
                Err(why) => (
                    finished(json!({"published": false, "why": why})),
                    format!("snapshot {key}: not published: {why}"),
                    true,
                ),
            },
            None => (
                finished(json!({"published": false, "why": "it has no staging folder"})),
                format!("snapshot {key}: not published: it has no staging folder"),
                true,
            ),
        },
        SettleKind::Exited(code) => {
            let why = format!("its command exited with {code}");
            (finished(json!({"published": false, "why": why})), format!("snapshot {key}: not published: {why}"), true)
        }
        // A cut or stopped fill never backs off: the next install fills again immediately.
        SettleKind::Cut => (
            JobEnd::Cut { session: mork_core::decide::SessionSeen::default() },
            format!("snapshot {key}: not published: its job ended early"),
            false,
        ),
        SettleKind::Stopped => (JobEnd::Stopped, format!("snapshot {key}: not published: its job ended early"), false),
        SettleKind::Failed(words) => {
            (failed(words), format!("snapshot {key}: not published: its job ended early"), true)
        }
    }
}

fn run_settlement(
    store: &Store,
    key: &str,
    staging: Option<&Path>,
    out_path: &Path,
    keep: usize,
    kind: SettleKind,
) -> (JobEnd, String, bool) {
    let (end, line, backoff) = publish_outcome(store, key, staging, kind);
    let out = std::fs::OpenOptions::new().append(true).open(out_path);
    let _ = out.and_then(|mut f| std::io::Write::write_all(&mut f, format!("{line}\n").as_bytes()));
    if let Some(dir) = staging {
        store.remove_staging(dir);
    }
    store.evict(keep);
    (end, line, backoff)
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
        self.pipe.snapshots.wait(key, purpose);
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
            inputs.push(SnapshotInput { path: path.clone(), executable: entry.starts_with("100755"), bytes });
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

    /// Offloads a fill job's publish, staging removal and eviction onto a worker thread so the loop stays responsive.
    pub(super) fn settle_snapshot(&mut self, job: &Job, exit: Option<&ExitRecord>) -> bool {
        let Some(Purpose::Snapshot { project, key }) = &job.purpose else { return false };
        let dir = self.job_dir(&job.id);
        let kind = if job.stop_requested || exit.is_some_and(|e| e.stopped) {
            SettleKind::Stopped
        } else {
            match (exit, exit.and_then(|e| e.code)) {
                (_, Some(code)) => SettleKind::Exited(code),
                (None, None) => SettleKind::Cut,
                (Some(e), None) => SettleKind::Failed(e.error.clone().unwrap_or_else(|| self.words(&dir))),
            }
        };
        let keep = self.ctx.config.projects.get(project).and_then(|p| p.npm_ci.as_ref()).map(|n| n.keep);
        let keep = keep.and_then(|k| usize::try_from(k).ok()).unwrap_or(0);
        let store = Store::new(&self.opts.home, project.as_str());
        let lock = self.pipe.snapshots.locks.of(project);
        let staging = staging_of(job);
        let (job_id, key, out, tx) = (job.id.clone(), key.clone(), dir.out(), self.tx.clone());
        self.pipe.snapshots.settling.insert(job_id.clone());
        std::thread::spawn(move || {
            let _held = lock.lock();
            let (end, line, backoff) = run_settlement(&store, &key, staging.as_deref(), &out, keep, kind);
            let _ = tx.send(Input::SnapshotSettled(Box::new(SnapshotSettled { job: job_id, end, line, backoff })));
        });
        true
    }

    /// Applies the background settlement of a fill job, recording backoff when failed and waking waiting installs.
    pub(super) fn snapshot_settled(&mut self, settled: SnapshotSettled) {
        self.pipe.snapshots.settling.remove(&settled.job);
        let Some(job) = self.state.jobs.get(&settled.job).filter(|j| j.settled.is_none()).cloned() else { return };
        if let Some(Purpose::Snapshot { project, key }) = &job.purpose {
            if settled.backoff && !job.stop_requested {
                self.pipe.snapshots.failed.insert(key.clone(), crate::clock::now_ms());
            }
            self.log(&format!("{project}: {}", settled.line));
            for purpose in self.pipe.snapshots.take_waiting(key) {
                self.pipe.work.wait(&purpose);
            }
        }
        self.finish_work(&job, if job.stop_requested { JobEnd::Stopped } else { settled.end });
    }

    /// At start: staging folders of no running fill, entries beyond each bound and stores no project keeps go.
    pub(super) fn sweep_snapshots(&self) {
        let fills = self.state.jobs.values().filter(|j| j.settled.is_none());
        let live: BTreeSet<PathBuf> =
            fills.filter(|j| matches!(j.purpose, Some(Purpose::Snapshot { .. }))).filter_map(staging_of).collect();
        let keep = |n: &NpmCi| usize::try_from(n.keep).unwrap_or(usize::MAX);
        let keeps: BTreeMap<String, usize> = (self.ctx.config.projects.iter())
            .filter_map(|(name, p)| Some((name.as_str().to_owned(), keep(p.npm_ci.as_ref()?))))
            .collect();
        let Ok(read) = std::fs::read_dir(self.opts.home.snapshots()) else { return };
        for project in read.filter_map(Result::ok) {
            let name = project.file_name().to_string_lossy().into_owned();
            let lock = self.pipe.snapshots.locks.of(&name);
            let _held = lock.lock();
            crate::snapshots::sweep_project(&self.opts.home, &name, keeps.get(&name).copied().unwrap_or(0), &live);
        }
    }
}

#[cfg(test)]
mod tests {
    // why: a failed fixture or assertion must fail the test.
    #![allow(clippy::unwrap_used)]

    use super::*;
    use crate::paths::Home;

    #[test]
    fn cut_and_stopped_fills_never_back_off_while_failed_fills_do() {
        let temp = std::env::temp_dir().join(format!("snapshot-settle-{}", crate::random::uuid().unwrap()));
        std::fs::create_dir_all(&temp).unwrap();
        let store = Store::new(&Home::new(&temp), "p");
        let manifest = Manifest { key: "k".into(), files: BTreeMap::new(), size: Default::default() };

        let cut_staging = store.stage("cut", &[], &manifest).unwrap();
        let out = temp.join("cut.out");
        std::fs::write(&out, "").unwrap();
        let (end, line, backoff) = run_settlement(&store, "k", Some(&cut_staging), &out, 3, SettleKind::Cut);
        assert!(matches!(end, JobEnd::Cut { .. }));
        assert!(!backoff, "a cut fill must not back off");
        assert!(line.contains("not published"));
        assert!(!cut_staging.exists());

        let stopped_staging = store.stage("stopped", &[], &manifest).unwrap();
        let (end, _, backoff) = run_settlement(&store, "k", Some(&stopped_staging), &out, 3, SettleKind::Stopped);
        assert!(matches!(end, JobEnd::Stopped));
        assert!(!backoff);
        assert!(!stopped_staging.exists());

        let failed_staging = store.stage("failed", &[], &manifest).unwrap();
        let (_, _, backoff) = run_settlement(&store, "k", Some(&failed_staging), &out, 3, SettleKind::Exited(1));
        assert!(backoff);
        assert!(!failed_staging.exists());

        let ok_staging = store.stage("ok", &[], &manifest).unwrap();
        std::fs::create_dir_all(ok_staging.join("work/node_modules/dep")).unwrap();
        std::fs::write(ok_staging.join("work/node_modules/dep/index.js"), "x").unwrap();
        let (_, line, backoff) = run_settlement(&store, "k", Some(&ok_staging), &out, 3, SettleKind::Exited(0));
        assert!(!backoff);
        assert!(line.ends_with(": published"), "{line}");
        assert!(store.has("k") && !ok_staging.exists());
        std::fs::remove_dir_all(&temp).unwrap();
    }

    #[test]
    fn waiting_purposes_track_by_key_and_clear_on_forget() {
        let mut s = Snapshots::default();
        let p1 = Purpose::Install { card: "ex-1".into(), cloned: None };
        let p2 = Purpose::Install { card: "ex-2".into(), cloned: None };
        s.wait("k", &p1);
        s.wait("k", &p1);
        s.wait("k", &p2);
        assert!(s.is_waiting(&p1.key()) && s.is_waiting(&p2.key()));
        s.forget(&p1.key());
        assert!(!s.is_waiting(&p1.key()) && s.is_waiting(&p2.key()));
        assert_eq!(s.take_waiting("k"), vec![p2.clone()]);
        assert!(!s.is_waiting(&p2.key()));
    }
}

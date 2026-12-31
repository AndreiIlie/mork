//! `mork doctor` (1.9): reports what is stale or orphaned, and changes nothing. One line
//! per finding, with the command that fixes it where one exists.

use std::collections::BTreeMap;
use std::path::Path;

use mork_core::maintenance::upkeep::KEEP_JOBS;
use mork_core::state::State;

use crate::builds;
use crate::jobs::context::wall_unavailable;
use crate::jobs::procs;
use crate::paths::Home;
use crate::runtime::upkeep::jobs_in_use;
use crate::store::{Store, StoreError};

/// What doctor knows of the state's jobs: settled or not, and when.
pub type JobsSeen = BTreeMap<String, Option<i64>>;

fn load_state(store: &Store, findings: &mut Vec<String>) -> Option<State> {
    store.load().inspect_err(|e| findings.push(e.to_string())).ok()
}

/// A state with complete clone ownership, or a finding explaining why it couldn't be read.
pub fn read_state(home: &Home, store: &Store, findings: &mut Vec<String>) -> Option<State> {
    let state = load_state(store, findings)?;
    with_clones(home, store, state, findings)
}

// The ended cards a clone is named for, which a start leaves in the store (fac-336): read, so a
// closed review's proofs are kept (fac-276).
fn with_clones(home: &Home, store: &Store, mut state: State, findings: &mut Vec<String>) -> Option<State> {
    let names = std::fs::read_dir(home.clones()).into_iter().flatten().flatten();
    let ids = names.map(|e| mork_types::CardId::new(e.file_name().to_string_lossy()));
    let ended = ids.filter(|c| state.unloaded.cards.contains_key(c)).collect();
    let records =
        store.cards_records(&ended).inspect_err(|e| findings.push(format!("cannot read ended cards: {e}"))).ok()?;
    for (id, r) in records {
        state.absorb(&id, r);
    }
    Some(state)
}

/// Every job the store holds, ended cards' included (fac-336), and a settled one whose folder was
/// pruned and `status` leaves out, so a process carrying its `MORK_JOB` is still reported (M5.30).
pub fn every_job(store: &Store) -> Option<JobsSeen> {
    store.jobs_seen().ok().map(|jobs| jobs.into_iter().collect())
}

/// A state opened read-only (no app running), and its jobs, which an integrity failure leaves
/// unknown and makes a finding.
pub fn from_file(home: &Home, findings: &mut Vec<String>) -> (Option<JobsSeen>, Option<State>) {
    if !home.state_db().exists() {
        return (Some(JobsSeen::new()), None);
    }
    let store = match Store::open_read_only(&home.state_db()) {
        Ok(s) => s,
        Err(e @ StoreError::Version { .. }) => {
            findings.push(e.to_string());
            return (None, None);
        }
        Err(e) => {
            let backup = builds::latest_backup(home).unwrap_or_else(|| "none".into());
            findings.push(format!(
                "the state can't be opened: {e}. The latest backup is {backup}; with Mork stopped, copy it over {}",
                home.state_db().display()
            ));
            return (None, None);
        }
    };
    let state = load_state(&store, findings);
    let jobs = state.as_ref().and_then(|_| every_job(&store));
    let state = state.and_then(|s| with_clones(home, &store, s, findings));
    if store.pragma("quick_check").ok().as_deref() != Some("ok") {
        let backup = builds::latest_backup(home).unwrap_or_else(|| "none".into());
        findings.push(format!(
            "the state failed SQLite's quick_check. The latest backup is {backup}; with Mork stopped, copy it over {}",
            home.state_db().display()
        ));
        return (None, state);
    }
    (jobs, state)
}

/// Every finding, given the jobs the state knows and the state (each `None` when it couldn't be read).
pub fn findings(home: &Home, jobs: Option<&JobsSeen>, state: Option<&State>, now: i64, tmp: &Path) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(jobs) = jobs {
        // Without a readable state we cannot know which folders are still needed.
        if let Some(state) = state {
            job_folders(home, jobs, state, now, &mut out);
        }
        job_processes(jobs, &mut out);
    }
    if let Some(p) = builds::pin(home)
        && !builds::binary(home, &p).exists()
    {
        out.push(format!("pin names {p}, which has no build: mork build {p}"));
    }
    if home.pin_next().exists() {
        out.push(format!("a pin.next is left from a reload that never finished: {}", home.pin_next().display()));
    }
    if let Some(why) = wall_unavailable() {
        out.push(format!("a wall can't start: {why}"));
    }
    test_homes(tmp, "mork-test-", &mut out);
    test_namespaces(&home.agent_home(), &mut out);
    test_namespaces(&home.own_home(), &mut out);
    // Without a readable state we cannot know which clones are live, so give no deletion advice (fac-725).
    if let Some(state) = state {
        orphan_clones(home, state, &mut out);
    }
    out
}

/// Whether a clone contains only the directory where review proofs are kept.
pub(crate) fn proofs_only(dir: &Path) -> bool {
    let Some((root, name)) = dir.parent().zip(dir.file_name()) else { return true };
    let Ok(folder) = mork_sys::open_beneath(root, Path::new(name)) else { return true };
    let Ok(entries) = mork_sys::read_dir_of(&folder) else { return true };
    entries.into_iter().all(|entry| entry.is_ok_and(|entry| entry.file_name() == ".git"))
}

fn orphan_clones(home: &Home, state: &State, out: &mut Vec<String>) {
    for e in std::fs::read_dir(home.clones()).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let owned = state.cards.get(&mork_types::CardId::new(name.clone())).is_some_and(|c| {
            // A closed review keeps only its `.git/mork/`, for the head that reopens it (fac-276, fac-601).
            c.stage.is_live() || (c.mode == mork_types::card::Mode::Review && proofs_only(&e.path()))
        });
        if !owned {
            out.push(format!("clone {name} belongs to no live card: rm -r {}", e.path().display()));
        }
    }
    let kept = mork_core::queue::candidates::clones(state);
    for e in std::fs::read_dir(home.trains()).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if !kept.contains(&name) {
            out.push(format!("train clone {name} belongs to no candidate: rm -r {}", e.path().display()));
        }
    }
    for c in state.cards.values() {
        // A container card's clones live in its seats' containers, not under `clones/`.
        let here = !mork_core::container::clones::owns(c);
        let made = here && c.stage.is_live() && c.stage != mork_types::card::Stage::Starting;
        if made && !home.clones().join(c.id.as_str()).is_dir() {
            out.push(format!("card {} is live, and its clone is gone: close it, or start it again", c.id));
        }
    }
}

fn job_folders(home: &Home, jobs: &JobsSeen, state: &State, now: i64, out: &mut Vec<String>) {
    let Ok(rd) = std::fs::read_dir(home.jobs()) else { return };
    let in_use = jobs_in_use(home, state);
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') || in_use.contains(&name) {
            continue;
        }
        match jobs.get(&name) {
            None => out.push(format!("job folder {name} is unknown to the state: rm -r {}", e.path().display())),
            Some(Some(t)) if *t < now - KEEP_JOBS => {
                out.push(format!("job folder {name} was settled over 3 days ago: rm -r {}", e.path().display()));
            }
            Some(_) => {}
        }
    }
}

fn job_processes(jobs: &JobsSeen, out: &mut Vec<String>) {
    for pid in procs::all_pids() {
        if let Some(job) = procs::environ_var(pid, "MORK_JOB")
            && jobs.get(&job).is_some_and(Option::is_some)
        {
            out.push(format!("process {pid} carries the MORK_JOB of settled job {job}: kill {pid}"));
        }
    }
}

fn test_namespaces(job_home: &Path, out: &mut Vec<String>) {
    // Earlier workspaces and test homes used `.t<6 hex>` folders beneath HOME (fac-471).
    let Ok(entries) = std::fs::read_dir(job_home) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let namespace = name.len() == 8 && name.starts_with(".t") && name[2..].bytes().all(|b| b.is_ascii_hexdigit());
        if namespace && entry.file_type().is_ok_and(|t| t.is_dir()) {
            test_homes(&entry.path(), "t-", out);
        }
    }
}

fn test_homes(tmp: &Path, prefix: &str, out: &mut Vec<String>) {
    let Ok(rd) = std::fs::read_dir(tmp) else { return };
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let modified = e
            .metadata()
            .ok()
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok());
        let old =
            modified.is_some_and(|m| crate::clock::now_ms() - i64::try_from(m.as_millis()).unwrap_or(0) > 3_600_000);
        if name.starts_with(prefix) && old {
            out.push(format!("test home older than an hour: rm -r {}", e.path().display()));
        }
    }
}

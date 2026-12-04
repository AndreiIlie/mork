// Keeping up: daily backups (2.8), pruning (2.9.2), and
// `logs/app.log`, rotated at 10 MB with five kept (1.3).

use std::collections::BTreeSet;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use mork_core::maintenance::upkeep;
use mork_core::messages::places;
use mork_core::state::State;
use mork_types::CardId;
use mork_types::action::{ActionStatus, ActionWhat};

use super::{Engine, Phase};
use crate::paths::Home;
use crate::{builds, clock, door, files};

const LOG_MAX: u64 = 10 * 1024 * 1024;

/// Appends a line to `logs/app.log`, rotating it.
pub fn log(home: &Home, line: &str) {
    let path = home.logs().join("app.log");
    files::rotate(&path, LOG_MAX, 5);
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
        let _ = writeln!(f, "{} {line}", clock::now_ms());
    }
}

impl Engine {
    /// At most once a real second.
    pub(super) fn upkeep(&mut self) {
        if self.last_upkeep.is_some_and(|t| clock::elapsed(t) < Duration::from_secs(1)) {
            return;
        }
        self.last_upkeep = Some(clock::instant());
        let now = clock::now_ms();
        self.refresh_routing(now);
        self.daily_backup(now);
        self.prune(now);
    }

    fn meta_ms(&self, key: &str) -> Option<i64> {
        self.store.meta(key).ok().flatten().and_then(|v| v.parse().ok())
    }

    fn daily_backup(&mut self, now: i64) {
        if !upkeep::daily_backup_due(self.meta_ms("last_daily_backup"), now) {
            return;
        }
        if let Err(e) = self.store.backup(&self.opts.home.backups(), now, "daily") {
            self.log(&format!("the daily backup failed: {e}"));
            return;
        }
        let _ = self.store.set_meta("last_daily_backup", &now.to_string());
        let dailies: Vec<(i64, std::path::PathBuf)> = std::fs::read_dir(self.opts.home.backups())
            .map(|rd| {
                rd.flatten()
                    .filter_map(|e| {
                        let name = e.file_name().to_string_lossy().into_owned();
                        let t = name.strip_suffix("-daily.db")?.rsplit('-').next()?.parse().ok()?;
                        Some((t, e.path()))
                    })
                    .collect()
            })
            .unwrap_or_default();
        let times: Vec<i64> = dailies.iter().map(|(t, _)| *t).collect();
        let gone = upkeep::dailies_to_remove(&times);
        for (t, p) in dailies {
            if gone.contains(&t) {
                let _ = std::fs::remove_file(p);
            }
        }
    }

    fn prune(&mut self, now: i64) {
        match upkeep::prune_step(self.meta_ms("last_prune"), now) {
            upkeep::Prune::Wait => return,
            upkeep::Prune::Start => {
                let _ = self.store.set_meta("last_prune", &now.to_string());
                return;
            }
            upkeep::Prune::Run => {}
        }
        let _ = self.store.set_meta("last_prune", &now.to_string());
        let home = &self.opts.home;
        for id in self.store.settled_before(now - upkeep::KEEP_JOBS).unwrap_or_default() {
            let _ = std::fs::remove_dir_all(home.job(&id));
        }
        let users = ArtifactUsers::new(home, &self.state);
        users.prune_seats(home);
        users.prune_cards(home, &self.state, |card| self.pipe.work.uses(card));
        let reload = match &self.phase {
            Phase::Reloading { target, .. } => Some(target.as_str()),
            Phase::Ready => None,
        };
        let jobs = self.state.jobs.values().filter(|j| j.settled.is_none()).map(|j| &j.spec);
        builds::prune(home, &self.opts.commit, reload, jobs);
        door::call::prune(home, self.state.actions.values(), now);
    }
}

#[derive(Default)]
struct ArtifactUsers {
    seat_dirs: BTreeSet<PathBuf>,
    seat_cards: BTreeSet<CardId>,
    job_cards: BTreeSet<CardId>,
}

impl ArtifactUsers {
    fn new(home: &Home, state: &State) -> Self {
        let mut users = Self::default();
        for a in state.agents.values().filter(|a| a.retiring.is_some() || !places::ended(state, a.place.as_str())) {
            if let Some(io) = a.io.as_deref() {
                users.seat_dirs.extend([home.seat_home(io), home.seat_io(io)]);
            }
            users.seat_cards.extend(places::card_of(state, a.place.as_str()));
        }
        let (work, clones) = (home.work(), home.clones());
        for j in state.jobs.values().filter(|j| j.settled.is_none()) {
            users
                .seat_dirs
                .extend(["HOME", "MORK_IO"].into_iter().filter_map(|k| j.spec.env.get(k).map(PathBuf::from)));
            let owner = j.owner.as_str().split('/').next().map(CardId::new);
            users.job_cards.extend(j.purpose.as_ref().and_then(|p| p.card().cloned()).or(owner));
            let cwd = Path::new(j.spec.host_cwd());
            users.job_cards.extend([&work, &clones].into_iter().filter_map(|root| folder_card(root, cwd)));
        }
        users
    }

    fn prune_seats(&self, home: &Home) {
        for root in [home.homes(), home.seat_ios()] {
            for path in files::child_dirs(&root).into_iter().flatten() {
                if !self.seat_dirs.contains(&path) {
                    let _ = std::fs::remove_dir_all(path);
                }
            }
        }
    }

    fn prune_cards(&self, home: &Home, state: &State, has_worker: impl Fn(&CardId) -> bool) {
        let eligible = |path: &Path| {
            let card = CardId::new(path.file_name()?.to_str()?);
            (places::ended(state, card.as_str()) && !self.job_cards.contains(&card)).then_some(card)
        };
        for path in files::child_dirs(&home.work()).into_iter().flatten() {
            if eligible(&path).is_some() {
                let _ = std::fs::remove_dir_all(path);
            }
        }
        let cleanup = clone_cleanup(state);
        for path in files::child_dirs(&home.clones()).into_iter().flatten() {
            let Some(card) = eligible(&path).filter(|c| !self.seat_cards.contains(c)) else { continue };
            if !cleanup.contains(&card)
                && !has_worker(&card)
                && super::review_proofs::proofs_only(&path).is_ok_and(|kept| !kept)
            {
                let _ = std::fs::remove_dir_all(path);
            }
        }
    }
}

// Normal cleanup can still need the head, handoff, mock or proofs, even after its action is held.
fn clone_cleanup(state: &State) -> BTreeSet<CardId> {
    let actions = state.actions.values().filter_map(|a| match (&a.what, a.status) {
        (
            ActionWhat::Take { card, .. } | ActionWhat::RemoveClone { card, .. },
            ActionStatus::Pending | ActionStatus::Started | ActionStatus::Held,
        ) => Some(card),
        _ => None,
    });
    actions.chain(state.owed_work.values().filter_map(|p| p.card())).cloned().collect()
}

fn folder_card(root: &Path, path: &Path) -> Option<CardId> {
    let name = path.strip_prefix(root).ok()?.iter().next()?.to_str()?;
    Some(CardId::new(name))
}

#[cfg(test)]
mod tests;

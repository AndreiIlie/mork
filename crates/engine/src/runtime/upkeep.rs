// Keeping up: daily backups (2.8), pruning (2.9.2), and
// `logs/app.log`, rotated at 10 MB with five kept (1.3).

use std::collections::BTreeSet;
use std::io::Write;
use std::path::Path;
use std::time::Duration;

use mork_core::maintenance::upkeep;
use mork_core::messages::places;
use mork_core::reviews::registry;
use mork_core::state::State;
use mork_types::CardId;
use mork_types::action::{ActionStatus, ActionWhat};

use super::{Engine, Phase};
use crate::paths::Home;
use crate::{builds, clock, door, files, jobs::published};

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
        let in_use = jobs_in_use(home, &self.state);
        let settled = self.store.settled_before(now - upkeep::KEEP_JOBS).unwrap_or_default();
        for id in settled.iter().filter(|id| !in_use.contains(*id)) {
            let _ = std::fs::remove_dir_all(home.job(id));
        }
        let users = ArtifactUsers::new(&self.state);
        // Older builds' seats had folders here, with copies of the logins in them.
        for path in [home.homes(), home.seat_ios()].iter().flat_map(|root| files::child_dirs(root)).flatten() {
            let _ = std::fs::remove_dir_all(path);
        }
        let state = &self.state;
        // A card that can't be read keeps its folders until it can.
        let unsettled = |card: &CardId| match state.cards.get(card) {
            Some(c) => registry::unsettled(c),
            None => self.store.card(card).map_or(true, |c| c.as_ref().is_some_and(registry::unsettled)),
        };
        users.prune_cards(home, state, |card| self.pipe.work.uses(card), unsettled);
        let reload = match &self.phase {
            Phase::Reloading { target, .. } => Some(target.as_str()),
            Phase::Ready => None,
        };
        let jobs = self.state.jobs.values().filter(|j| j.settled.is_none()).map(|j| &j.spec);
        builds::prune(home, &self.opts.commit, reload, jobs);
        door::call::prune(home, self.state.actions.values(), now);
        self.sweep_builds();
        self.sweep_candidates();
        self.sweep_attachments();
    }
}

/// The jobs whose folders hold a file still needed, however long ago they settled: an image that an
/// open ask shows, or the bundle an unfinished take reads.
pub(crate) fn jobs_in_use(home: &Home, state: &State) -> BTreeSet<String> {
    let asked: BTreeSet<u64> = state.asks.values().filter(|a| a.open).filter_map(|a| a.seq).collect();
    let images = state.messages.iter().filter(|m| asked.contains(&m.seq)).flat_map(|m| &m.images);
    let taken = state.actions.values().filter_map(|a| match (&a.what, a.status) {
        (ActionWhat::Take { job, .. }, ActionStatus::Pending | ActionStatus::Started | ActionStatus::Held) => {
            Some(job.as_str())
        }
        _ => None,
    });
    images.filter_map(|src| published::job_of(home, src)).chain(taken).map(str::to_owned).collect()
}

#[derive(Default)]
struct ArtifactUsers {
    seat_cards: BTreeSet<CardId>,
    job_cards: BTreeSet<CardId>,
}

impl ArtifactUsers {
    fn new(state: &State) -> Self {
        let mut users = Self::default();
        for a in state.agents.values().filter(|a| a.retiring.is_some() || !places::ended(state, a.place.as_str())) {
            users.seat_cards.extend(places::card_of(state, a.place.as_str()));
        }
        for j in state.jobs.values().filter(|j| j.settled.is_none()) {
            let owner = j.owner.as_str().split('/').next().map(CardId::new);
            users.job_cards.extend(j.purpose.as_ref().and_then(|p| p.card().cloned()).or(owner));
        }
        users
    }

    fn prune_cards(
        &self,
        home: &Home,
        state: &State,
        has_worker: impl Fn(&CardId) -> bool,
        unsettled: impl Fn(&CardId) -> bool,
    ) {
        let eligible = |path: &Path| {
            let card = CardId::new(path.file_name()?.to_str()?);
            (places::ended(state, card.as_str()) && !self.job_cards.contains(&card)).then_some(card)
        };
        for path in files::child_dirs(&home.work()).into_iter().flatten() {
            if eligible(&path).is_some() {
                let _ = std::fs::remove_dir_all(path);
            }
        }
        for path in files::child_dirs(&home.findings()).into_iter().flatten() {
            if eligible(&path).is_some_and(|card| !unsettled(&card)) {
                let _ = std::fs::remove_dir_all(path);
            }
        }
        let cleanup = clone_cleanup(state);
        for path in files::child_dirs(&home.clones()).into_iter().flatten() {
            let Some(card) = eligible(&path).filter(|c| !self.seat_cards.contains(c)) else { continue };
            if !cleanup.contains(&card) && !has_worker(&card) && !crate::doctor::proofs_only(&path) {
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

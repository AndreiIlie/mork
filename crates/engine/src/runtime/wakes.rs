// `wakes.json` keeps pending wakes across reloads (fac-340), including batches a waiter may still need (fac-663).

mod waiting;

use std::collections::{BTreeMap, VecDeque};

use serde::Deserialize;

use mork_core::messages::wakes::Entry;
use mork_core::state::{Change, State};
use mork_types::card::{Card, Mode};
use mork_types::{CardId, ProjectId};

use super::{Engine, upkeep};
use crate::files;
use crate::paths::Home;
use waiting::{Batch, Waiter};

#[derive(Default)]
pub struct Wakes {
    queues: BTreeMap<ProjectId, VecDeque<Entry>>,
    // Cards that ended, their lines held until they settle.
    ending: Vec<CardId>,
    waiting: BTreeMap<ProjectId, Waiter>,
    delivering: BTreeMap<ProjectId, Batch>,
}

// What `wakes.json` holds.
#[derive(Default, Deserialize)]
struct Kept {
    queues: BTreeMap<ProjectId, VecDeque<Entry>>,
    ending: Vec<CardId>,
}

impl Wakes {
    fn prune(&mut self, project: &ProjectId, state: &State) -> bool {
        // A waiter owns a fixed prefix until its writer reports success or drops the batch.
        if self.delivering.contains_key(project) {
            return false;
        }
        let Some(queue) = self.queues.get_mut(project) else { return false };
        let before = queue.len();
        queue.retain(|e| e.live(state));
        queue.len() != before
    }

    fn save(&self, home: &Home) -> std::io::Result<()> {
        let kept = serde_json::json!({ "queues": &self.queues, "ending": &self.ending });
        files::write_json(&home.wakes(), &kept)
    }

    /// The wakes as `wakes.json` kept them; a missing file is none, an unreadable one is logged.
    pub fn open(home: &Home) -> Self {
        let kept = files::read_json::<Kept>(&home.wakes()).unwrap_or_else(|e| {
            upkeep::log(home, &format!("the kept wake lines couldn't be read: {e}"));
            None
        });
        let Kept { queues, ending } = kept.unwrap_or_default();
        Self { queues, ending, ..Self::default() }
    }
}

impl Engine {
    fn has_live_wakes(&mut self, project: &ProjectId) -> bool {
        if self.wakes.prune(project, &self.state) {
            self.wakes_keep();
        }
        !self.wakes.delivering.contains_key(project) && self.wakes.queues.get(project).is_some_and(|q| !q.is_empty())
    }

    // Writes the queues and the ended cards after a change to either.
    fn wakes_keep(&self) {
        if let Err(e) = self.wakes.save(&self.opts.home) {
            self.log(&format!("the wake lines couldn't be kept: {e}"));
        }
    }

    // The cards these changes end: live before, done or closed after. Read before the state commits them. A review
    // card's end wakes nobody (fac-330).
    pub(super) fn cards_ending(&self, changes: &[Change]) -> Vec<Card> {
        changes
            .iter()
            .filter_map(|c| match c {
                Change::PutCard(card) if !card.stage.is_live() && card.mode != Mode::Review => Some(card),
                _ => None,
            })
            .filter(|card| self.state.cards.get(&card.id).is_some_and(|was| was.stage.is_live()))
            .map(|card| (**card).clone())
            .collect()
    }

    pub(super) fn wakes_note(&mut self, changes: &[Change], ended: &[Card]) {
        let events: Vec<_> = changes
            .iter()
            .filter_map(|c| match c {
                Change::AddOrchestratorEvent(e) => Some((e.project.clone(), Entry::from_event(&e.what)?)),
                _ => None,
            })
            .collect();
        for (project, line) in events {
            self.wake_queue(project, line);
        }
        for c in ended {
            // Ended again before it settled: still one line.
            if !self.wakes.ending.contains(&c.id) {
                self.wakes.ending.push(c.id.clone());
                self.wakes_keep();
            }
        }
    }

    // A finished reload's announcement, as main says it, wakes Mork's own orchestrator alone (fac-386).
    pub(super) fn wakes_reloaded(&mut self, text: String) {
        if let Some(project) = self.ctx.config.mork.project.clone() {
            self.wake_queue(project, Entry::Line(text));
        }
    }

    pub(super) fn wake_line(&mut self, project: ProjectId, text: String) {
        self.wake_queue(project, Entry::Line(text));
    }

    fn wake_queue(&mut self, project: ProjectId, line: Entry) {
        if self.ctx.config.projects.get(&project).is_some_and(|p| p.orchestrator_waits) {
            self.wakes.queues.entry(project).or_default().push_back(line);
            self.wakes_keep();
        }
    }

    // Each ended card that settled is queued, saying what it left; one live again since, or gone, never is.
    fn wakes_settle(&mut self) {
        // One kept across a reload may not have loaded (fac-336): read before it is judged.
        let unloaded = &self.state.unloaded.cards;
        let cards = self.wakes.ending.iter().filter(|c| unloaded.contains_key(*c)).cloned().collect();
        self.load(&mork_core::state::unloaded::Wanted { cards, ..Default::default() });
        let ending = std::mem::take(&mut self.wakes.ending);
        let before = ending.clone();
        for id in ending {
            let Some(card) = self.state.cards.get(&id).filter(|c| !c.stage.is_live()) else { continue };
            if !mork_core::messages::wakes::settled(&self.state, card) {
                self.wakes.ending.push(id);
                continue;
            }
            let mork = self.ctx.config.mork.project.as_ref();
            let line = mork_core::messages::wakes::ended(&self.state, card, mork);
            let project = card.project.clone();
            self.wake_queue(project, Entry::Line(line));
        }
        if self.wakes.ending != before {
            self.wakes_keep();
        }
    }

    pub(super) fn wakes_tick(&mut self) {
        self.wakes_settle();
        self.tick_waiting_wakes();
    }
}

//! The state `core` decides on and the changes it makes (1.12.1), which the engine loads at start and applies as they
//! commit; what it leaves in the store unloaded, and the names made from it.

pub mod names;
pub mod unloaded;

use std::collections::BTreeMap;

use mork_types::CardId;
use mork_types::action::Action;
use mork_types::ask::Ask;
use mork_types::card::{BoardCard, Card};
use mork_types::lease::{Lease, Pass};
use mork_types::state::{Agent, Job, Message, MessageKind, Place};
use mork_types::usage::Limit;
use mork_types::{AgentKey, JobId};
use serde::{Deserialize, Serialize};

/// A model's credit rejection on one Claude subscription.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreditClosure {
    pub stamp: Option<String>,
    pub reset_ms: Option<i64>,
}

/// Everything `core` decides on.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct State {
    pub revision: u64,
    pub agents: BTreeMap<AgentKey, Agent>,
    pub places: BTreeMap<mork_types::PlaceId, Place>,
    pub jobs: BTreeMap<JobId, Job>,
    pub messages: Vec<Message>,
    pub next_seq: u64,
    pub cards: BTreeMap<CardId, Card>,
    pub sandboxes: BTreeMap<CardId, mork_types::sandbox::Sandbox>,
    /// The containers of report cards' seats, by name.
    pub containers: BTreeMap<String, mork_types::container::Container>,
    pub notes: BTreeMap<u64, mork_types::note::Note>,
    /// Each board card's attached files, by project and card, whether or not it has a run.
    pub attachments: BTreeMap<(mork_types::ProjectId, CardId), mork_types::attachments::Attachments>,
    /// The last allocated note id survives deletion, so triage cannot delete a later note by an old id.
    pub notes_last: u64,
    /// Asks by id, open and answered.
    pub asks: BTreeMap<mork_types::AskId, Ask>,
    /// The latest read of each usage-limit window, by [`Limit::key`].
    pub limits: BTreeMap<String, Limit>,
    /// The stance held on each pool, by [`mork_types::usage::pool_key`] (fac-794): absent is normal.
    pub stances: BTreeMap<String, mork_types::usage::Held>,
    pub pool_resets: BTreeMap<(String, mork_types::usage::ResetSource), mork_types::usage::ResetEntry>,
    pub claude_reset_cutoffs: BTreeMap<String, i64>,
    /// Claude subscription pools whose latest credential stamp failed authentication (fac-856).
    pub auth_expired: BTreeMap<String, String>,
    /// Credit rejections indexed by Claude pool and model.
    pub credit_closures: BTreeMap<String, BTreeMap<String, CreditClosure>>,
    /// Outward actions, by id (2.5).
    pub actions: BTreeMap<mork_types::ActionId, Action>,
    /// Test leases, by id (4.9), and the suite passes remembered (4.9.6).
    pub leases: BTreeMap<mork_types::LeaseId, Lease>,
    pub passes: Vec<Pass>,
    /// Jobs of no agent's turn owed and not yet recorded, by purpose key (2.2.2, M3.9): stored in the transaction that
    /// owes them, so a crash before the job is recorded loses none.
    pub owed_work: BTreeMap<String, mork_types::work::Purpose>,
    /// The orchestrators' streams' next line's number, one sequence for all projects (fac-119, fac-244):
    /// its lines are stored, never loaded.
    pub orchestrator_next: u64,
    pub landings: BTreeMap<mork_types::ProjectId, u64>,
    pub baselines: BTreeMap<(mork_types::ProjectId, mork_types::lookback::Read), mork_types::lookback::Baseline>,
    pub lookbacks: BTreeMap<mork_types::ProjectId, BTreeMap<mork_types::lookback::Read, mork_types::lookback::Cursor>>,
    /// Completed Pulses toward the next Deep sweep, rebuilt from lookback journal rows at start.
    pub deep_sweep_pulses: BTreeMap<mork_types::ProjectId, u32>,
    /// The memories' files, by [`mork_types::memory::MemoryFile::key`] (fac-159).
    pub memory_files: BTreeMap<String, mork_types::memory::MemoryFile>,
    /// Each memory's cumulative counts, by its name.
    pub memory_tallies: BTreeMap<String, mork_types::memory::Tally>,
    /// The boards' cards as last read: an index, read again from the files, never stored.
    pub board: BTreeMap<CardId, BoardCard>,
    /// What the store holds that wasn't loaded (fac-336): ended cards' records, filled at load.
    pub unloaded: unloaded::Unloaded,
    /// What the engine knows of the world that `core` decides on, and isn't stored: the
    /// token's identity, the open PRs seen first.
    pub world: World,
}

/// The parts of the world `core` decides on that the engine reads again after a restart.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct World {
    /// Read acknowledgements from running job streams, reconstructed when their output is replayed.
    pub live_reads: BTreeMap<JobId, Vec<u64>>,
    /// The token is the operator's own account, or Bitbucket refuses it (3.7.2, 4.11.5): why. Stored
    /// (M3.2), unlike the rest of the world.
    pub token_refused: BTreeMap<mork_types::ProjectId, String>,
    /// The open PRs of each Bitbucket project, as the poller last read them; a project the poller
    /// hasn't looked at yet has none (4.16.1).
    pub open_prs: BTreeMap<mork_types::ProjectId, Vec<mork_types::work::OpenPr>>,
    /// Each project's checks folder, at the commit the engine last read (4.7.7).
    pub checks_folders: BTreeMap<mork_types::ProjectId, String>,
    /// Each board's id prefix, from its `config.yml`: a board with no card yet has one (M5.27).
    pub board_prefixes: BTreeMap<mork_types::ProjectId, String>,
}

/// One change to the state. A transaction is a list of them (2.4).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "change", rename_all = "kebab-case")]
// why: a decision's changes are few and short-lived; boxing the agent they mostly carry buys nothing.
#[allow(clippy::large_enum_variant)]
pub enum Change {
    PutAgent(Agent),
    RemoveAgent {
        key: AgentKey,
    },
    PutPlace(Place),
    PutJob(Box<Job>),
    AddMessage(Message),
    PutNote(Box<mork_types::note::Note>),
    RemoveNote {
        id: u64,
    },
    PutAttachments(Box<mork_types::attachments::Attachments>),
    PutCard(Box<Card>),
    PutSandbox(Box<mork_types::sandbox::Sandbox>),
    RemoveSandbox {
        card: CardId,
    },
    PutContainer(Box<mork_types::container::Container>),
    RemoveContainer {
        name: String,
    },
    /// A relayed command's outcome: in the store only, until its sandbox's record goes.
    PutRelayOutcome(Box<mork_types::relay::Outcome>),
    PutAsk(Ask),
    PutLimit(Limit),
    RemoveLimit {
        key: String,
    },
    PoolReset(mork_types::usage::PoolReset),
    PutClaudeResetCutoff {
        account: String,
        at_ms: i64,
    },
    /// A pool's stance, set (fac-794).
    PutStance(mork_types::usage::Held),
    /// A pool's stance, cleared.
    RemoveStance {
        pool: String,
    },
    /// A Claude pool's credential stamp failed authentication (fac-856).
    PutAuthExpired {
        account: String,
        stamp: String,
    },
    /// A Claude pool's failed auth stamp cleared after refresh or config removal (fac-856).
    ClearAuthExpired {
        account: String,
    },
    PutCreditClosure {
        account: String,
        model: String,
        closure: CreditClosure,
    },
    PutAction(Box<Action>),
    PutLease(Lease),
    RemoveLease {
        id: mork_types::LeaseId,
    },
    AddPass(Pass),
    /// A line of a project's orchestrator's stream (fac-119, fac-244), stored until its hook has read past it.
    AddOrchestratorEvent(mork_types::orchestrator::OrchestratorEvent),
    PutBaseline(mork_types::lookback::Baseline),
    PutLandings {
        project: mork_types::ProjectId,
        count: u64,
    },
    PutLookback(mork_types::lookback::Cursor),
    SetDeepSweepPulses {
        project: mork_types::ProjectId,
        count: u32,
    },
    PutMemoryFile(Box<mork_types::memory::MemoryFile>),
    RemoveMemoryFile {
        key: String,
    },
    PutMemoryTally(mork_types::memory::Tally),
    /// A job owed (`StartJob`), stored until it is recorded.
    PutOwedWork(mork_types::work::Purpose),
    RemoveOwedWork {
        key: String,
    },
    /// The boards' cards, read again, and each board's id prefix from its `config.yml` (M5.27):
    /// in memory only, never stored.
    SetBoard {
        cards: Vec<BoardCard>,
        prefixes: BTreeMap<mork_types::ProjectId, String>,
    },
    /// The token's verdict (3.7.2): stored, and read again at each start.
    SetTokenRefused {
        project: mork_types::ProjectId,
        refused: Option<String>,
    },
    /// A project's open PRs, as the poller read them: in memory only.
    SetOpenPrs {
        project: mork_types::ProjectId,
        prs: Vec<mork_types::work::OpenPr>,
    },
    /// A project's checks folder's commit, or `None` when unreadable or gone: in memory only, read again at start.
    SetChecksFolder {
        project: mork_types::ProjectId,
        commit: Option<String>,
    },
}

impl Change {
    /// Whether the store keeps it: the in-memory parts of the state aren't stored.
    pub fn is_stored(&self) -> bool {
        !matches!(
            self,
            Self::SetBoard { .. }
                | Self::SetOpenPrs { .. }
                | Self::SetChecksFolder { .. }
                | Self::SetDeepSweepPulses { .. }
        )
    }
}

impl State {
    pub fn apply(&mut self, c: &Change) {
        match c {
            Change::PutAgent(a) => {
                self.agents.insert(a.key.clone(), a.clone());
            }
            Change::RemoveAgent { key } => {
                self.agents.remove(key);
            }
            Change::PutPlace(p) => {
                self.places.insert(p.id.clone(), p.clone());
            }
            Change::PutJob(j) => {
                if j.settled.is_some() {
                    self.world.live_reads.remove(&j.id);
                }
                self.jobs.insert(j.id.clone(), (**j).clone());
            }
            Change::AddMessage(m) => {
                self.next_seq = self.next_seq.max(m.seq + 1);
                self.messages.push(m.clone());
            }
            Change::PutCard(c) => {
                self.cards.insert(c.id.clone(), (**c).clone());
            }
            Change::PutAsk(a) => {
                self.asks.insert(a.id.clone(), a.clone());
            }
            Change::PutLimit(_) | Change::RemoveLimit { .. } | Change::PutStance(_) | Change::RemoveStance { .. } => {
                self.apply_pool(c)
            }
            Change::PoolReset(_) | Change::PutClaudeResetCutoff { .. } => self.apply_pool(c),
            Change::PutAuthExpired { .. } | Change::ClearAuthExpired { .. } | Change::PutCreditClosure { .. } => {
                self.apply_pool(c);
            }
            Change::PutAction(a) => {
                self.actions.insert(a.id.clone(), (**a).clone());
            }
            Change::PutLease(_) | Change::RemoveLease { .. } => self.apply_lease(c),
            Change::AddPass(p) => self.passes.push(p.clone()),
            Change::PutSandbox(_) | Change::RemoveSandbox { .. } | Change::PutRelayOutcome(_) => self.apply_more(c),
            Change::PutContainer(_)
            | Change::RemoveContainer { .. }
            | Change::PutNote(_)
            | Change::PutAttachments(_)
            | Change::RemoveNote { .. } => self.apply_more(c),
            Change::PutOwedWork(_)
            | Change::RemoveOwedWork { .. }
            | Change::AddOrchestratorEvent(_)
            | Change::PutBaseline(_)
            | Change::PutLandings { .. }
            | Change::PutLookback(_)
            | Change::SetDeepSweepPulses { .. } => self.apply_more(c),
            Change::PutMemoryFile(_) | Change::RemoveMemoryFile { .. } | Change::PutMemoryTally(_) => {
                self.apply_memory(c);
            }
            Change::SetBoard { .. }
            | Change::SetTokenRefused { .. }
            | Change::SetOpenPrs { .. }
            | Change::SetChecksFolder { .. } => self.apply_world(c),
        }
    }

    fn apply_lease(&mut self, c: &Change) {
        if let Change::PutLease(l) = c {
            self.leases.insert(l.id.clone(), l.clone());
        } else if let Change::RemoveLease { id } = c {
            self.leases.remove(id);
        }
    }

    fn apply_pool(&mut self, c: &Change) {
        if let Change::PutLimit(l) = c {
            self.limits.insert(l.key(), l.clone());
        } else if let Change::RemoveLimit { key } = c {
            self.limits.remove(key);
        } else if let Change::PoolReset(r) = c {
            self.apply_reset(r);
        } else if let Change::PutClaudeResetCutoff { account, at_ms } = c {
            self.claude_reset_cutoffs.insert(account.clone(), *at_ms);
        } else if let Change::PutStance(h) = c {
            self.stances.insert(h.pool.clone(), h.clone());
        } else if let Change::RemoveStance { pool } = c {
            self.stances.remove(pool);
        } else if let Change::PutAuthExpired { account, stamp } = c {
            self.auth_expired.insert(account.clone(), stamp.clone());
        } else if let Change::ClearAuthExpired { account } = c {
            self.auth_expired.remove(account);
        } else if let Change::PutCreditClosure { account, model, closure } = c {
            self.credit_closures.entry(account.clone()).or_default().insert(model.clone(), closure.clone());
        }
    }

    fn apply_reset(&mut self, r: &mork_types::usage::PoolReset) {
        let key = (r.pool.clone(), r.source);
        if let Some(at_ms) = r.at_ms {
            let entry = mork_types::usage::ResetEntry { at_ms, note: r.note.clone(), url: r.url.clone() };
            self.pool_resets.insert(key, entry);
        } else {
            self.pool_resets.remove(&key);
        }
    }

    fn apply_more(&mut self, c: &Change) {
        if let Change::PutOwedWork(w) = c {
            self.owed_work.insert(w.key(), w.clone());
        } else if let Change::RemoveOwedWork { key } = c {
            self.owed_work.remove(key);
        } else if let Change::AddOrchestratorEvent(e) = c {
            self.orchestrator_next = self.orchestrator_next.max(e.seq + 1);
        } else if let Change::PutSandbox(s) = c {
            self.sandboxes.insert(s.card.clone(), (**s).clone());
        } else if let Change::RemoveSandbox { card } = c {
            self.sandboxes.remove(card);
        } else if let Change::PutContainer(b) = c {
            self.containers.insert(b.name.clone(), (**b).clone());
        } else if let Change::RemoveContainer { name } = c {
            self.containers.remove(name);
        } else if let Change::PutNote(n) = c {
            self.notes_last = self.notes_last.max(n.id);
            self.notes.insert(n.id, (**n).clone());
        } else if let Change::RemoveNote { id } = c {
            self.notes.remove(id);
        } else if let Change::PutAttachments(a) = c {
            self.attachments.insert((a.project.clone(), a.card.clone()), (**a).clone());
        } else if let Change::PutBaseline(b) = c {
            self.baselines.insert((b.project.clone(), b.read), b.clone());
        } else if let Change::PutLandings { project, count: n } = c {
            self.landings.insert(project.clone(), *n);
        } else if let Change::PutLookback(c) = c {
            self.lookbacks.entry(c.project.clone()).or_default().insert(c.read, c.clone());
        } else if let Change::SetDeepSweepPulses { project, count } = c {
            self.deep_sweep_pulses.insert(project.clone(), *count);
        }
    }

    fn apply_memory(&mut self, c: &Change) {
        if let Change::PutMemoryFile(f) = c {
            self.memory_files.insert(f.key(), (**f).clone());
        } else if let Change::RemoveMemoryFile { key } = c {
            self.memory_files.remove(key);
        } else if let Change::PutMemoryTally(t) = c {
            self.memory_tallies.insert(t.memory.clone(), t.clone());
        }
    }

    fn apply_world(&mut self, c: &Change) {
        if let Change::SetBoard { cards, prefixes } = c {
            self.board = cards.iter().map(|c| (c.id.clone(), c.clone())).collect();
            self.world.board_prefixes = prefixes.clone();
        } else if let Change::SetTokenRefused { project, refused: reason } = c {
            if let Some(r) = reason {
                self.world.token_refused.insert(project.clone(), r.clone());
            } else {
                self.world.token_refused.remove(project);
            }
        } else if let Change::SetOpenPrs { project, prs } = c {
            self.world.open_prs.insert(project.clone(), prs.clone());
        } else if let Change::SetChecksFolder { project, commit } = c {
            if let Some(commit) = commit {
                self.world.checks_folders.insert(project.clone(), commit.clone());
            } else {
                self.world.checks_folders.remove(project);
            }
        }
    }

    /// Applies a whole transaction, raising the revision once when it changed anything.
    pub fn commit(&mut self, changes: &[Change]) {
        for c in changes {
            self.apply(c);
        }
        if changes.iter().any(Change::is_stored) {
            self.revision += 1;
        }
    }

    /// The messages of a place, oldest first. A stored `Feedback` message (a build before the
    /// survey posted them) is in none.
    pub fn messages_in<'a>(&'a self, place: &str) -> impl Iterator<Item = &'a Message> {
        self.messages.iter().filter(move |m| m.place == place && m.kind != MessageKind::Feedback)
    }
}

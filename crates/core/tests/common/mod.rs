// fac-653: the engine's part, played for `core` alone (1.12.1): a state, `decide`, and the answers a test gives
// for the jobs and actions `core` asks for.

// why: test code: a failed unwrap is the test failing; each test binary uses part of this.
#![allow(dead_code, clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod cards;
mod jobs;
mod train;

use std::collections::BTreeMap;

use mork_core::decide::{Ctx, Decision, Event, Intent, decide};
use mork_types::Command;
use mork_types::action::{Action, ActionWhat};
use mork_types::card::{BoardCard, Card, Stage};
use mork_types::config::{Cli, Config, PoolConfig};
use mork_types::protocol::ErrorBody;
use mork_types::routing::Costs;
use mork_types::state::{Message, Sender};
use mork_types::usage::ClaudeAccountStatus;
use mork_types::{CardId, Sha};
use serde_json::{Value, json};

/// Mork's home, as the jobs' paths name it.
pub const HOME: &str = "/f";

/// A commit hash made from a short name, so tests read `sha("h1")`.
pub fn sha(name: &str) -> Sha {
    let hex: String = name.bytes().map(|b| format!("{b:02x}")).collect();
    Sha::new(format!("{hex:0<40}"))
}

/// The test config: a local project `web` and a Bitbucket project `ex`, with checks and a test command, neither the
/// mork's own project, whose suite would owe its wall tests a second run.
pub fn config() -> Config {
    let c = json!({
        "mork": {"project": "mork"},
        "git": {"author": "Mork Test <t@example.invalid>"},
        "pools": {
            "codex": {"monthly": 200},
            "live": {"cli": "claude"}
        },
        "projects": {
            "web": {"repo": "/r/web", "board": {"kind": "markdown", "path": "/b/web"}, "test": "npm test",
                    "checks": {"command": "checks", "folder": "/c/web"}},
            "ex": {"repo": "/r/ex", "board": {"kind": "markdown", "path": "/b/ex"}, "test": "npm test",
                   "forge": {"kind": "bitbucket", "workspace": "ws", "slug": "ex", "merge": "approval"},
                   "checks": {"command": "checks", "folder": "/c/ex"}}
        }
    });
    let mut cfg: Config = serde_json::from_value(c).unwrap();
    cfg.pool_order = vec!["codex".into(), "live".into()];
    cfg
}

/// The test score table: one codex gpt-6.2-sol xhigh row for each seat and topic, so every engine choice is that pair.
pub fn scores() -> mork_types::choice::Scores {
    scores_with(&[])
}

pub fn scores_with(extra: &[Value]) -> mork_types::choice::Scores {
    let keys = [
        "builder.reasoning",
        "review-foreman",
        "builder.ui",
        "builder.backend",
        "builder.data",
        "builder.text",
        "researcher.code",
        "researcher.web",
        "reviewer.correctness",
        "reviewer.design",
        "reviewer.integrity",
        "reviewer.performance",
    ];
    let mut rows: Vec<Value> = keys
        .iter()
        .map(|seat| json!({"seat": seat, "cli": "codex", "model": "gpt-6.2-sol", "effort": "xhigh", "elo": 1000, "price": 1}))
        .collect();
    rows.extend_from_slice(extra);
    let table = json!({"demand": {"default": [100, 100, 100, 100, 100]},
                       "fixed": {"pulse": 2.5, "deep-sweep": 3.5, "dream": 2.5, "pr-review": 3.0}, "scores": rows});
    mork_types::choice::Scores::parse(&table.to_string()).unwrap()
}

pub fn reset_command(pool: &str, at: i64) -> Value {
    let (year, month, day, hour, minute, second) = mork_core::state::names::civil_from_ms(at);
    let timestamp = format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z");
    json!({"pool.reset": {"pool": pool, "timestamp": timestamp}})
}

/// A whole reply of a role, with its outcome and its hand's headline.
pub fn reply(outcome: &str, headline: &str) -> Value {
    json!({
        "hand": {"color": "grey", "headline": headline, "message": "A message.", "ask": false},
        "messages": [], "findings": [], "risks": [],
        "outcome": outcome, "schema": mork_types::reply::SCHEMA_VERSION,
        "review": (outcome == "built").then_some(3.5)
    })
}

/// A first session's recap of its outline: it hands off what the first deliverable's fresh session must know.
pub fn outline_recap() -> Value {
    let mut r = reply("brief-ready", "The outline");
    r["hand"]["message"] = json!("The outline: one deliverable.");
    r["handoff"] = json!("Read src first.");
    r
}

/// What head `head` makes of the files it changes: each file's content its own at every head (fac-95).
pub fn contents(head: &str, files: &[&str]) -> mork_types::review::Contents {
    files.iter().map(|f| ((*f).to_owned(), format!("100644 {}", sha(&format!("{head}:{f}"))))).collect()
}

/// The simulated engine.
pub struct Sim {
    pub state: mork_core::state::State,
    pub config: Config,
    pub now: i64,
    pub claude_accounts: BTreeMap<String, ClaudeAccountStatus>,
    pub vibe_status: mork_types::usage::VibePoolStatus,
    pub reservation_costs: Option<Costs>,
    pub unavailable_ports: std::collections::BTreeSet<u16>,
    /// The score table engine choices read.
    pub scores: mork_types::choice::Scores,
    /// Intents not yet carried out.
    pub intents: Vec<Intent>,
    /// Journal rows emitted by `decide`, in order, for timeline-backed view tests.
    pub journal: Vec<(i64, String, Option<String>, Value)>,
    /// The base's tip as the mirror has it: what a fetch and a take read.
    pub tip: &'static str,
    next: u32,
}

impl Sim {
    pub fn new() -> Self {
        Self {
            state: mork_core::state::State {
                stances: ["codex", "claude live", "agy gemini", "agy 3p"]
                    .into_iter()
                    .map(|pool| {
                        (
                            pool.into(),
                            mork_types::usage::Held {
                                pool: pool.into(),
                                stance: mork_types::usage::Stance::Burn,
                                until_ms: None,
                            },
                        )
                    })
                    .collect(),
                ..Default::default()
            },
            config: config(),
            now: 1_792_000_000_000,
            claude_accounts: [("live".into(), ClaudeAccountStatus::ready_with("stamp-live"))].into(),
            vibe_status: mork_types::usage::VibePoolStatus::default(),
            reservation_costs: None,
            unavailable_ports: Default::default(),
            scores: scores(),
            intents: Vec::new(),
            journal: Vec::new(),
            tip: "base1",
            next: 0,
        }
    }

    pub fn price_pool(&mut self, pool: &str, monthly: u32) {
        if let Some(name) = pool.strip_prefix("claude ") {
            let entry = self
                .config
                .pools
                .entry(name.into())
                .or_insert_with(|| PoolConfig { cli: Some(Cli::Claude), ..Default::default() });
            entry.cli = Some(Cli::Claude);
            entry.monthly = Some(monthly);
            if !self.config.pool_order.iter().any(|p| p == name) {
                self.config.pool_order.push(name.into());
            }
        } else {
            let entry = self.config.pools.entry(pool.into()).or_default();
            entry.monthly = Some(monthly);
            if !self.config.pool_order.iter().any(|p| p == pool) {
                self.config.pool_order.push(pool.into());
            }
        }
    }

    pub fn add_claude_pool(&mut self, name: &str, monthly: Option<u32>, label: Option<&str>) {
        self.config.pools.insert(
            name.into(),
            PoolConfig { cli: Some(Cli::Claude), label: label.map(str::to_owned), monthly, ..Default::default() },
        );
        if !self.config.pool_order.iter().any(|p| p == name) {
            self.config.pool_order.push(name.into());
        }
        self.claude_accounts.insert(name.into(), ClaudeAccountStatus::ready_with(format!("stamp-{name}")));
    }

    pub fn clear_prices(&mut self) {
        for pool in self.config.pools.values_mut() {
            pool.monthly = None;
        }
    }

    pub fn ctx(&self) -> Ctx<'_> {
        Ctx {
            reservation_costs: self.reservation_costs.as_ref(),
            scores: &self.scores,
            now: self.now,
            config: &self.config,
            unavailable_ports: &self.unavailable_ports,
            faults: false,
            skip_stall_nudges: false,
            claude_accounts: &self.claude_accounts,
            vibe_status: &self.vibe_status,
        }
    }

    /// Decides one event and commits its changes, a second later than the last.
    pub fn apply(&mut self, e: Event) -> Decision {
        self.now += 1000;
        let d = decide(&self.state, &e, self.ctx());
        self.state.commit(&d.changes);
        for j in &d.journal {
            self.journal.push((self.now, j.kind.clone(), j.card.clone(), j.data.clone()));
        }
        self.intents.extend(d.intents.iter().cloned());
        d
    }

    /// One command, from a sender, as JSON (`{"start": {"card": "web-1", "difficulty": "3.5"}}`).
    pub fn cmd(&mut self, from: Sender, cmd: Value) -> Result<Value, ErrorBody> {
        let cmd = Command::parse(&cmd, false)
            .map_err(|e| ErrorBody::new(mork_types::protocol::ErrorCode::Invalid, e.message))?;
        self.apply(Event::Command { from, cmd }).answer.unwrap_or(Ok(Value::Null))
    }

    pub fn operator(&mut self, cmd: Value) -> Result<Value, ErrorBody> {
        self.cmd(Sender::Operator, cmd)
    }

    /// Puts a card on its project's board, `Backlog`, as the engine reads it.
    pub fn board(&mut self, id: &str, project: &str) {
        let title = format!("The title of {id}");
        let description = format!("The description of {id}.");
        let text = mork_core::board::new_card(&id.to_uppercase(), &title, &description, "2026-11-21 10:00")
            .map(|(_, t)| t)
            .unwrap()
            .replace("status: To Do", "status: Backlog");
        let card = BoardCard {
            id: CardId::new(id),
            project: project.into(),
            title,
            description,
            acceptance: vec![format!("{id} is accepted")],
            status: "Backlog".into(),
            labels: Vec::new(),
            done_status: "Done".into(),
            file: format!("tasks/{id} - title.md"),
            text,
            prefix: project.to_owned(),
        };
        self.apply(Event::BoardsRead { cards: vec![card], prefixes: BTreeMap::new() });
    }

    pub fn card(&self, id: &str) -> Card {
        self.state.cards.get(&CardId::new(id)).cloned().unwrap_or_else(|| panic!("no card {id}"))
    }

    pub fn stage(&self, id: &str) -> Stage {
        self.card(id).stage
    }

    pub fn messages(&self, place: &str) -> Vec<Message> {
        self.state.messages_in(place).cloned().collect()
    }

    /// A place's requests from the engine to `to`.
    pub fn engine_to(&self, place: &str, to: &str) -> Vec<Message> {
        let to_them = |m: &Message| m.from == Sender::Engine && m.to.as_deref() == Some(to);
        self.messages(place).into_iter().filter(to_them).collect()
    }

    pub fn actions(&self) -> Vec<Action> {
        self.state.actions.values().cloned().collect()
    }

    /// Whether any action of the card's state matches `what`, whatever its status.
    pub fn has_action(&self, what: impl Fn(&ActionWhat) -> bool) -> bool {
        self.state.actions.values().any(|a| what(&a.what))
    }

    /// Whether an agent is owed a turn now.
    pub fn owed(&self, key: &str) -> bool {
        mork_core::agents::turns::due(&self.state, self.ctx()).iter().any(|k| k.as_str() == key)
    }
}

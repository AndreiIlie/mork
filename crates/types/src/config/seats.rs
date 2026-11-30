use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::Config;

/// A foreman's child choices by role and review kind; an absent or empty list grants no selection.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Picks {
    #[serde(default, rename = "planner", skip_serializing)]
    retired_planner: Vec<serde_json::Value>,
    #[serde(default)]
    pub researcher: Vec<PickModel>,
    #[serde(default)]
    pub reviewer: ReviewPicks,
}

impl Picks {
    /// The role's explicit permissions for its review kind, independent of its defaults.
    pub fn for_role(&self, role: &str, review: Option<ReviewKind>) -> &[PickModel] {
        match (role, review) {
            ("researcher", _) => &self.researcher,
            ("reviewer", Some(ReviewKind::Inside)) => &self.reviewer.inside,
            ("reviewer", Some(ReviewKind::Outside)) => &self.reviewer.outside,
            _ => &[],
        }
    }
}

/// A reviewer's explicit permissions for each review kind, with no permission inherited between kinds.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewPicks {
    #[serde(default)]
    pub inside: Vec<PickModel>,
    #[serde(default)]
    pub outside: Vec<PickModel>,
}

/// A configured child model, independent of any seat's defaults.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PickModel {
    pub cli: Cli,
    pub model: String,
    pub label: String,
    pub efforts: Vec<Effort>,
}

/// `[seats.<name>]`: any key of 3.1's table, overriding its default.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SeatOverride {
    pub tools: Option<Vec<String>>,
    pub web: Option<bool>,
    pub credentials: Option<String>,
    pub env: Option<BTreeMap<String, String>>,
    /// Claude Code's advisor model (fac-5): `advisorModel` in the turn's settings. Claude seats only.
    pub advisor: Option<String>,
    /// Whether its turns run in a wall (fac-25).
    pub wall: Option<Wall>,
}

/// A seat's wall (fac-25): its turns walled, or run with none, its deny list in Claude's settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Wall {
    Full,
    None,
}

/// The CLIs a seat runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, PartialOrd, Ord)]
#[serde(rename_all = "lowercase")]
pub enum Cli {
    Claude,
    Codex,
    Agy,
}

/// An effort (3.1.5): the levels the CLIs know; [`Cli::takes`] names each model's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Effort {
    Low,
    Medium,
    High,
    Xhigh,
    Max,
}

impl Effort {
    /// Efforts a foreman may choose for its child.
    pub const PICKED: [Self; 2] = [Self::High, Self::Xhigh];

    /// Every supported level, lowest first.
    pub const ALL: [Self; 5] = [Self::Low, Self::Medium, Self::High, Self::Xhigh, Self::Max];

    /// The levels available for explicit selections outside the operator's own pick.
    /// Configured seats and auto pass pairs may use a supported `max` effort.
    pub const OFFERED: [Self; 4] = [Self::Low, Self::Medium, Self::High, Self::Xhigh];

    /// A level by its word.
    pub fn parse(word: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|e| e.as_str() == word)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
            Self::Xhigh => "xhigh",
            Self::Max => "max",
        }
    }
}

impl Cli {
    /// A CLI by its word, as a job's command names it and `pick --cli` does (fac-96).
    pub fn parse(word: &str) -> Option<Self> {
        [Self::Claude, Self::Codex, Self::Agy].into_iter().find(|c| c.as_str() == word)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::Agy => "agy",
        }
    }

    /// The efforts `model` on this CLI runs at, in order (fac-661).
    pub fn efforts(self, model: &str) -> &'static [Effort] {
        match self {
            Self::Agy if matches!(model, OPUS | SONNET | CARBON) => &[Effort::Low, Effort::Medium, Effort::High],
            Self::Agy => &Effort::OFFERED,
            Self::Claude | Self::Codex => &Effort::ALL,
        }
    }

    /// Whether `model` on this CLI runs at `effort`.
    pub fn takes(self, model: &str, effort: Effort) -> bool {
        self.efforts(model).contains(&effort)
    }
}

/// A seat, its defaults merged with the config's overrides.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Seat {
    pub name: String,
    pub cli: Cli,
    pub model: String,
    pub effort: Effort,
    pub label: String,
    /// The seat's own `tools`, when its config sets them; else every tool of its CLI but
    /// `CLAUDE_BLOCKED` (fac-127).
    pub tools: Option<Vec<String>>,
    pub web: bool,
    pub credentials: Option<String>,
    pub env: BTreeMap<String, String>,
    /// The advisor model a Claude seat consults mid-turn (fac-5), if any.
    pub advisor: Option<String>,
    pub wall: Wall,
}

/// The tools a Claude seat never gets, by name: they wait on someone, outlive the turn or leave its
/// folder, which a headless engine can't follow (fac-127).
pub const CLAUDE_BLOCKED: &[&str] = &[
    "AskUserQuestion",
    "EnterPlanMode",
    "ExitPlanMode",
    "CronCreate",
    "CronDelete",
    "CronList",
    "ScheduleWakeup",
    "Monitor",
    "RemoteTrigger",
    "Workflow",
    "PushNotification",
    "EnterWorktree",
    "ExitWorktree",
];

/// Opus 5.5's model id.
pub const OPUS: &str = "claude-opus-5-5";
/// GPT-6.2 Sol's model id.
pub const SOL: &str = "gpt-6.2-sol";
pub(super) const SONNET: &str = "claude-sonnet-5-5";
pub(super) const ASTRA: &str = "gpt-6.2-astra";
/// Gemini 4 Neon's model id; agy takes `<model>-<effort>`.
pub const NEON: &str = "gemini-4-neon";
pub(super) const CARBON: &str = "gemini-4-carbon";
pub(super) const HYDROGEN: &str = "gemini-4-hydrogen";
/// agy's third-party quota bucket (fac-661); its Gemini Models bucket stays `account`.
pub const AGY_3P_BUCKET: &str = "3p";

/// The agy quota bucket `model` draws from: Gemini models use `account`, all others `3p` (fac-661).
pub fn agy_bucket(model: &str) -> &'static str {
    if model.starts_with("gemini-") { "account" } else { AGY_3P_BUCKET }
}

/// Whether only the operator's own pick may explicitly select this model.
pub fn barred(model: &str) -> bool {
    let m = model.to_ascii_lowercase();
    m.contains("fable") || m.contains("astra")
}

/// Standard API dollars per million tokens, in thousandths: uncached input, cache read, 30m write, output.
pub const CODEX_PRICES: &[(&str, [u64; 4])] = &[
    (SOL, [2000, 100, 2500, 10000]),
    (ASTRA, [8000, 400, 10000, 40000]),
    ("gpt-6.1-sol", [2000, 100, 2500, 10000]),
    ("gpt-6.1-terra", [1000, 50, 1250, 5000]),
    ("gpt-6-astra", [10000, 1000, 12500, 50000]),
    ("gpt-6-luna", [100, 10, 125, 500]),
];

/// agy models' standard API dollars per million tokens, in thousandths and as `CODEX_PRICES`: thinking is output.
pub const AGY_PRICES: &[(&str, [u64; 4])] = &[
    (NEON, [3000, 150, 0, 15000]),
    (CARBON, [4000, 200, 0, 20000]),
    (HYDROGEN, [1500, 75, 0, 7500]),
    (OPUS, [4000, 200, 0, 20000]),
    (SONNET, [2000, 100, 0, 10000]),
];

/// Whether a review is linked to our work or reviews outside work.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReviewKind {
    Inside,
    Outside,
}

/// The CLI a configured model runs on, where its id tells.
pub fn cli_of_model(model: &str) -> Option<Cli> {
    MODEL_CATALOG
        .iter()
        .chain(OPERATOR_MODELS)
        .find(|c| c.1 == model)
        .map(|c| c.0)
        .or_else(|| CODEX_PRICES.iter().any(|(id, _)| *id == model).then_some(Cli::Codex))
        .or_else(|| model.starts_with("claude-").then_some(Cli::Claude))
}

/// Known models offered alongside configured models, without defining a foreman's permissions.
pub const MODEL_CATALOG: &[(Cli, &str, &str)] = &[
    (Cli::Claude, SONNET, "sonnet"),
    (Cli::Claude, OPUS, "opus 5.5"),
    (Cli::Claude, "claude-haiku-5-5", "haiku"),
    (Cli::Codex, "gpt-6.1-terra", "terra"),
    (Cli::Codex, SOL, "sol"),
    (Cli::Agy, NEON, "Gemini 4 Neon"),
    (Cli::Agy, CARBON, "Carbon (Gemini 4)"),
    (Cli::Agy, HYDROGEN, "Hydrogen (Gemini 4)"),
    (Cli::Agy, OPUS, "opus 5.5"),
    (Cli::Agy, SONNET, "sonnet"),
];

/// Additional models offered to the operator's own pick alone (fac-441, fac-615), and the labels configured seats take.
pub const OPERATOR_MODELS: &[(Cli, &str, &str)] =
    &[(Cli::Claude, "claude-fable-5-2", "fable 5.2"), (Cli::Codex, ASTRA, "astra"), (Cli::Codex, "gpt-6-luna", "luna")];

/// The seat name of a card's foreman, using the review policies on a review card.
pub fn foreman_seat(review: bool) -> &'static str {
    if review { "review-foreman" } else { "foreman" }
}

/// Role names accepted in seat configuration.
pub const SEAT_NAMES: &[&str] = &["builder", "foreman", "review-foreman", "reviewer", "researcher", "baseline", "echo"];

impl Config {
    /// The seat's wall applies to any pair it runs.
    pub fn seat_wall(&self, name: &str) -> Wall {
        self.seats.get(name).and_then(|o| o.wall).unwrap_or(Wall::Full)
    }

    /// Builds a seat from an explicit pair and its configured tools and wall.
    pub fn seat(&self, name: &str, cli: Cli, model: String, label: String, effort: Effort) -> Seat {
        let o = self.seats.get(name).cloned().unwrap_or_default();
        Seat {
            name: name.to_owned(),
            cli,
            model,
            effort,
            label,
            tools: o.tools,
            web: o.web.unwrap_or(true),
            credentials: o.credentials,
            env: o.env.unwrap_or_default(),
            advisor: o.advisor.filter(|_| cli == Cli::Claude),
            wall: o.wall.unwrap_or(Wall::Full),
        }
    }
}

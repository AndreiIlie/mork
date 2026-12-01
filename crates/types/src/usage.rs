//! Usage limits (1.4.8, Claude 10; Codex 7): the latest read of each window.

use serde::{Deserialize, Serialize};

/// A window's display name: the 5h, week and Fable pools, or the vendor's other window name.
pub fn short_name(window: &str) -> String {
    match window {
        "five_hour" => "5h".into(),
        "seven_day" => "week".into(),
        "seven_day_overage_included" => "fable".into(),
        w => w.strip_prefix("seven_day_").map_or_else(|| w.to_owned(), |m| format!("week {m}")),
    }
}

/// A window's length, from its name, when it says one (5.10.3, M4.23).
pub fn length_ms(window: &str) -> Option<i64> {
    let short = short_name(window);
    let n = |t: &str| t.parse::<i64>().ok();
    match short.as_str() {
        w if w == "week" || w == "fable" || w.starts_with("week ") => Some(7 * 86_400_000),
        w if w.ends_with('h') => n(&w[..w.len() - 1]).map(|h| h * 3_600_000),
        w if w.ends_with('m') => n(&w[..w.len() - 1]).map(|m| m * 60_000),
        _ => None,
    }
}

/// The Claude account and organization whose plan owns a reading.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Account {
    pub id: String,
    pub plan: String,
}

/// The window an agy turn's own quota stop is kept under, reached until the reset it reported (fac-835).
pub const LIMIT_WINDOW: &str = "limit";

/// The label shared by quota readings and selections that use the same pool.
pub fn pool_name(cli: crate::config::Cli, bucket: &str) -> String {
    match (cli, bucket) {
        (crate::config::Cli::Agy, "account") => "agy gemini".to_owned(),
        (crate::config::Cli::Agy, b) => format!("agy {b}"),
        (cli, _) => cli.as_str().to_owned(),
    }
}

/// The key a pool's stance is held under: its name, and for Claude the account's id, so a switch never inherits one.
pub fn pool_key(cli: crate::config::Cli, bucket: &str, account: Option<&str>) -> String {
    match (cli, account) {
        (crate::config::Cli::Claude, Some(id)) => format!("claude {id}"),
        _ => pool_name(cli, bucket),
    }
}

/// A prediction belongs to its source, so editing one source preserves the others.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ResetSource {
    Manual,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PoolReset {
    pub pool: String,
    pub source: ResetSource,
    pub at_ms: Option<i64>,
}

/// The operator’s setting for a quota pool (fac-794).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Stance {
    /// Count the pool's spare as full, and a pool with no weekly reading as open.
    Burn,
    /// Count the pool's spare as none.
    Save,
    /// Close the pool.
    Skip,
}

/// A stance held on one pool, by [`pool_key`]. Absence is the normal stance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Held {
    pub pool: String,
    pub stance: Stance,
    /// The weekly reset it was set until, after which the pool is normal again; none holds until changed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until_ms: Option<i64>,
}

impl Held {
    /// Whether the stance still counts at `now_ms`.
    pub fn in_force(&self, now_ms: i64) -> bool {
        self.until_ms.is_none_or(|until| until > now_ms)
    }
}

/// One usage-limit window of a CLI's account (1.4.8, Claude 10; Codex 7).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Limit {
    /// `claude`, `codex` or `agy`.
    pub cli: crate::config::Cli,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<Account>,
    /// The bucket: the account's own, or a model's (`seven_day_opus`, `gpt-6-astra`).
    pub bucket: String,
    /// The window: `5h`, `week`, a CLI's own name, or `<n>m`.
    pub window: String,
    pub percent: Option<u32>,
    pub resets_at: Option<i64>,
    pub reached: bool,
    pub seen_ms: i64,
}

impl Limit {
    /// The reset in epoch milliseconds, whether the CLI reported seconds or milliseconds.
    pub fn reset_ms(&self) -> Option<i64> {
        self.resets_at.map(|r| if r < 100_000_000_000 { r.saturating_mul(1000) } else { r })
    }

    /// A reading expires at its reported reset.
    pub fn expired(&self, now_ms: i64) -> bool {
        self.reset_ms().is_some_and(|r| r <= now_ms)
    }

    /// Its key in the state: one latest value per CLI, account, bucket and window.
    pub fn key(&self) -> String {
        match &self.account {
            Some(a) => format!("{}/{}/{}/{}", self.cli.as_str(), a.id, self.bucket, self.window),
            None => format!("{}/{}/{}", self.cli.as_str(), self.bucket, self.window),
        }
    }

    /// The display name of this limit's pool: `agy gemini` or `agy 3p` for agy, else its CLI (fac-661).
    pub fn pool_name(&self) -> String {
        pool_name(self.cli, &self.bucket)
    }

    /// The key its pool's stance is held under (fac-794).
    pub fn pool_key(&self) -> String {
        pool_key(self.cli, &self.bucket, self.account.as_ref().map(|a| a.id.as_str()))
    }

    /// The same read, apart from when it was seen: a change worth a journal line (1.4.7.2).
    pub fn same_as(&self, other: &Self) -> bool {
        self.key() == other.key()
            && self.account == other.account
            && self.percent == other.percent
            && self.resets_at == other.resets_at
            && self.reached == other.reached
    }
}

/// One role's dollar share in the rolling burn period.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoleBurn {
    pub role: String,
    pub cents: u64,
    pub unknown: bool,
}

/// Prompt cache use for a CLI and launch model observed during the burn period.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelCache {
    pub cli: String,
    pub model: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache_hit_percent: Option<u32>,
}

/// Tightest weekly pool's estimated cards remaining.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CardsLeft {
    pub pool_id: String,
    pub pool: String,
    pub cards: u64,
}

/// Rolling 7-day burn summary returned in `usage`'s answer.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecentBurn {
    pub since_ms: i64,
    pub total_cents: u64,
    pub unknown: bool,
    pub roles: Vec<RoleBurn>,
    pub ended_cards: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub average_cents: Option<u64>,
    pub cache_by_model: Vec<ModelCache>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cards_left: Option<CardsLeft>,
    /// The last 14 local days, oldest first, for the Usage charts (fac-696).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub daily: Vec<DayBurn>,
}

/// One local day's spend and landed cards (fac-696).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DayBurn {
    /// The day's local midnight, in epoch ms, at the screen's current offset.
    pub day_ms: i64,
    pub cents: u64,
    /// A turn of the day had no known price.
    pub unknown: bool,
    /// Cards that landed that day.
    pub landed: u64,
}

#[derive(Debug, Serialize)]
pub struct UsageAnswer {
    pub usage: UsageView,
}

#[derive(Debug, Serialize)]
pub struct UsageView {
    pub by_pool: Vec<String>,
    /// Every pool with its stance, those with no reading included (fac-794).
    pub pools: Vec<crate::view::PoolView>,
    pub limits: Vec<LimitView>,
    pub contexts: Vec<ContextView>,
    pub recent_burn: RecentBurn,
}

#[derive(Debug, Serialize)]
pub struct ContextView {
    pub agent: crate::AgentKey,
    pub used: u64,
    pub window: Option<u64>,
    pub model: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct LimitView {
    pub cli: crate::config::Cli,
    pub account: Option<Account>,
    pub bucket: String,
    pub window: String,
    pub name: String,
    pub percent: Option<u32>,
    pub resets_at: Option<i64>,
    pub reached: bool,
    pub seen_ms: i64,
    pub length_ms: Option<i64>,
    pub source: String,
    pub age_ms: i64,
    pub unknown: Option<String>,
}
